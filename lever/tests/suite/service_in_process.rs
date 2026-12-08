//! Fast in-process `Service` integration tests exercising Lever's core logic
//! directly against `FakeHarness` and real SQLite (`Store`) in milliseconds.

use crate::common;

use common::TempDir;
use common::fake_harness::{FakeHarnessHandle, FakeSessionDiscoverer, RecordedCall};
use crowbar_lever::discovery::SessionDiscoverer;
use crowbar_lever::harness::{
    EffortOption, EffortSelector, ExternalSession, HarnessCapabilities, HarnessCommand, HarnessConfig, HarnessDialect,
    HarnessEvent, ImportedTurn, ModelCatalog, ModelOption, SessionHistory, TurnOutcome,
};
use crowbar_lever::log::Log;
use crowbar_lever::service::{
    DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service, unix_now,
};
use crowbar_lever::store::Store;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

fn fake_config() -> HarnessConfig {
    HarnessConfig {
        id: "fake".into(),
        name: "Fake".into(),
        program: "fake-harness".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        dialect: Some(HarnessDialect::GenericAcp),
    }
}

fn full_capabilities() -> HarnessCapabilities {
    HarnessCapabilities {
        supports_modes: true,
        supports_steering: true,
        supports_list_sessions: true,
        supports_load_session: true,
        supports_delete_session: true,
        supports_prompt_images: false,
        holds_prompt_during_subagent_request: true,
    }
}

fn build_service(
    dir: &TempDir,
    caps: HarnessCapabilities,
    discoverer: Option<Box<dyn SessionDiscoverer>>,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).expect("open real sqlite store");
    let log = Log::open(log_path).expect("open log");
    let handle = FakeHarnessHandle::new(caps);
    let svc = Service::new(
        store,
        Some(fake_config()),
        Box::new(handle.factory()),
        discoverer,
        None,
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    (svc, handle, log, db_path)
}

fn drive_init_and_session(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    thread_id: &str,
    session_id: &str,
    mode: &str,
) {
    handle.set_session_mode(session_id, mode);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread_id.into(),
        session_id: session_id.into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc.on_harness_readable(log);
}

#[test]
fn in_process_turn_lifecycle_persists_to_sqlite_and_streams_events() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let out = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "send", "text": "hello world" }),
        &mut log,
    );
    let reply = out.reply.unwrap();
    assert_eq!(reply["reply"], "sent");
    let thread_id = reply["thread"].as_str().unwrap().to_string();
    assert_eq!(reply["turn"], 1);
    assert_eq!(handle.spawns(), 1);

    drive_init_and_session(&mut svc, &handle, &mut log, &thread_id, "s-1", "ask-first");

    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { thread_id: tid, turn: 1, session_id, text, .. }
            if tid == &thread_id && session_id == "s-1" && text == "hello world"
    )));

    handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: thread_id.clone(),
            text: "hi ".into(),
        },
        HarnessEvent::Act {
            thread_id: thread_id.clone(),
            harness_call_id: "call-1".into(),
            is_new: true,
            kind: Some("read".into()),
            title: Some("Read README".into()),
            state: Some("done".into()),
            detail: None,
        },
        HarnessEvent::TextChunk {
            thread_id: thread_id.clone(),
            text: "there".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread_id.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.broadcasts.iter().any(|b| b.message["event"] == "done"));
    // The act says where in the answer it fell, and the words after it
    // come as a paragraph of their own, to who watches as in the record.
    let said: Vec<&str> = effects
        .broadcasts
        .iter()
        .filter(|b| b.message["event"] == "text")
        .filter_map(|b| b.message["text"].as_str())
        .collect();
    assert_eq!(said, vec!["hi ", "\n\nthere"]);
    let act = effects.broadcasts.iter().find(|b| b.message["event"] == "act").unwrap();
    assert_eq!(act.message["at"], 3);

    let resumed = svc
        .handle_request(
            2,
            true,
            false,
            &json!({ "op": "resume", "thread": thread_id }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(resumed["reply"], "resumed");
    assert_eq!(resumed["working"], false);
    assert_eq!(resumed["turns"][0]["answer"], "hi \n\nthere");
    assert_eq!(resumed["turns"][0]["state"], "done");
    assert_eq!(resumed["turns"][0]["acts"][0]["title"], "Read README");
    assert_eq!(resumed["turns"][0]["acts"][0]["at"], 3);
}

#[test]
fn a_subagents_act_says_where_it_fell_and_its_words_after_it_come_as_a_paragraph() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let out = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "send", "text": "look around" }),
        &mut log,
    );
    let thread_id = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread_id, "s-1", "ask-first");

    let says = |text: &str| HarnessEvent::SubagentMessage {
        thread_id: thread_id.clone(),
        harness_subagent_id: "child-1".into(),
        title: Some("Helper".into()),
        role: "answer".into(),
        text: text.into(),
    };
    handle.push_events([
        says("Reading it."),
        HarnessEvent::SubagentAct {
            thread_id: thread_id.clone(),
            harness_subagent_id: "child-1".into(),
            subagent_title: None,
            harness_call_id: "call-1".into(),
            kind: Some("read".into()),
            title: Some("Read README".into()),
            state: Some("done".into()),
            detail: None,
        },
        says("Found two"),
        says(" files."),
    ]);
    let effects = svc.on_harness_readable(&mut log);
    let said: Vec<&str> = effects
        .broadcasts
        .iter()
        .filter(|b| b.message["event"] == "subagent-text")
        .filter_map(|b| b.message["text"].as_str())
        .collect();
    assert_eq!(said, vec!["Reading it.", "\n\nFound two", " files."]);
    let act = effects
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "subagent-act")
        .unwrap();
    assert_eq!(act.message["at"], 11);

    let resumed = svc
        .handle_request(
            2,
            true,
            false,
            &json!({ "op": "resume", "thread": thread_id }),
            &mut log,
        )
        .reply
        .unwrap();
    let sub = &resumed["turns"][0]["subagents"][0];
    assert_eq!(sub["messages"][0]["text"], "Reading it.\n\nFound two files.");
    assert_eq!(sub["acts"][0]["at"], 11);
}

#[test]
fn in_process_steering_accepted_vs_declined_and_fifo_queue_drain() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "first" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // Steer #0: accepted by harness.
    let steer1 = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "keep it brief" }),
        &mut log,
    );
    assert!(steer1.reply.is_none(), "steering reply waits on harness");
    let steer_id = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("harness asked to steer");

    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id,
        taken: Ok(()),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects
            .replies
            .iter()
            .any(|r| r.peer_id == 2 && r.message["reply"] == "steered")
    );

    // Steer #1: declined by harness -> falls back to ADR 0037 queued message.
    let steer2 = svc.handle_request(
        3,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "second turn queued" }),
        &mut log,
    );
    assert!(steer2.reply.is_none());
    let steer_id2 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .unwrap();
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id2,
        taken: Err("busy".into()),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects
            .replies
            .iter()
            .any(|r| r.peer_id == 3 && r.message["reply"] == "queued")
    );

    // A third message sent while a message is already queued queues behind it without steering.
    let queued3 = svc
        .handle_request(
            4,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "third turn queued" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued3["reply"], "queued");
    let q3_id = queued3["queued"].as_str().unwrap().to_string();
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Steer { .. }))
    );

    // Unqueue the third message before turn 1 ends.
    let unq = svc
        .handle_request(
            4,
            true,
            false,
            &json!({ "op": "unqueue", "thread": tid, "queued": q3_id }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(unq["reply"], "ok");

    // Finishing turn 1 drains "second turn queued" automatically as turn 2.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { turn: 2, text, .. } if text == "second turn queued"
    )));
}

#[test]
fn capability_supports_steering_false_queues_immediately_without_calling_steer() {
    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "first" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    let queued = svc
        .handle_request(
            2,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "next" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued");
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Steer { .. })),
        "harness with supports_steering=false must never receive steer()"
    );
}

#[test]
fn capability_holds_prompt_during_subagent_request_controls_subagent_prompt_blocking() {
    // 1. Harness with holds_prompt_during_subagent_request = true (OpenCode 2.4.1):
    //    refuses new send while a subagent permission request waits.
    let dir1 = TempDir::new();
    let mut caps_hold = full_capabilities();
    caps_hold.holds_prompt_during_subagent_request = true;
    let (mut svc1, h1, mut log1, _) = build_service(&dir1, caps_hold, None);

    let tid1 = svc1
        .handle_request(1, true, false, &json!({ "op": "send", "text": "spawn" }), &mut log1)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc1, &h1, &mut log1, &tid1, "s-1", "ask-first");
    h1.push_events([
        HarnessEvent::SubagentUpdated {
            thread_id: tid1.clone(),
            harness_subagent_id: "sub-h-1".into(),
            title: Some("Worker".into()),
            state: Some("working".into()),
            error: None,
            from_launcher: false,
        },
        HarnessEvent::PromptFinished {
            thread_id: tid1.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
        HarnessEvent::PermissionRequested {
            thread_id: tid1.clone(),
            harness_subagent_id: Some("sub-h-1".into()),
            subagent_title: Some("Worker".into()),
            handle: 10,
            harness_call_id: "call-sub".into(),
            kind: Some("command".into()),
            title: "Run cmd".into(),
            detail: None,
            path: None,
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        },
    ]);
    svc1.on_harness_readable(&mut log1);
    let refused = svc1
        .handle_request(
            2,
            true,
            false,
            &json!({ "op": "send", "thread": tid1, "text": "hello" }),
            &mut log1,
        )
        .reply
        .unwrap();
    assert_eq!(refused["reply"], "error");
    assert_eq!(refused["code"], "subagent-asks");

    // 2. Harness with holds_prompt_during_subagent_request = false (Codex / Claude Code):
    //    allows a new prompt to proceed even while a subagent permission request waits.
    let dir2 = TempDir::new();
    let mut caps_free = full_capabilities();
    caps_free.holds_prompt_during_subagent_request = false;
    let (mut svc2, h2, mut log2, _) = build_service(&dir2, caps_free, None);

    let tid2 = svc2
        .handle_request(1, true, false, &json!({ "op": "send", "text": "spawn" }), &mut log2)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc2, &h2, &mut log2, &tid2, "s-2", "ask-first");
    h2.push_events([
        HarnessEvent::SubagentUpdated {
            thread_id: tid2.clone(),
            harness_subagent_id: "sub-h-2".into(),
            title: Some("Worker".into()),
            state: Some("working".into()),
            error: None,
            from_launcher: false,
        },
        HarnessEvent::PromptFinished {
            thread_id: tid2.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
        HarnessEvent::PermissionRequested {
            thread_id: tid2.clone(),
            harness_subagent_id: Some("sub-h-2".into()),
            subagent_title: Some("Worker".into()),
            handle: 20,
            harness_call_id: "call-sub".into(),
            kind: Some("command".into()),
            title: "Run cmd".into(),
            detail: None,
            path: None,
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        },
    ]);
    svc2.on_harness_readable(&mut log2);
    h2.take_calls();

    let allowed = svc2
        .handle_request(
            2,
            true,
            false,
            &json!({ "op": "send", "thread": tid2, "text": "proceed alongside subagent" }),
            &mut log2,
        )
        .reply
        .unwrap();
    assert_eq!(allowed["reply"], "sent");
    assert_eq!(allowed["turn"], 2);
    assert!(h2.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { turn: 2, text, .. } if text == "proceed alongside subagent"
    )));
}

#[test]
fn in_process_permission_answer_and_withdraw_lifecycle() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "run" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");

    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: tid.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 42,
        harness_call_id: "call-perm".into(),
        kind: Some("command".into()),
        title: "Run tests".into(),
        detail: Some("cargo test".into()),
        path: None,
        answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Deny".into())],
        questions: Vec::new(),
    });
    let effects = svc.on_harness_readable(&mut log);
    let req_id = effects
        .broadcasts
        .iter()
        .find_map(|b| (b.message["event"] == "request").then(|| b.message["request"].as_str().unwrap().to_string()))
        .expect("request event broadcast");

    // Activity reports waiting thread.
    let watch = svc
        .handle_request(2, true, false, &json!({ "op": "watch" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(watch["waiting"], json!([tid]));

    // Invalid answer is rejected cleanly.
    let bad = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "answer", "thread": tid, "request": req_id, "answer": "bogus" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(bad["code"], "invalid-answer");

    // Valid answer forwards to harness and clears waiting.
    let ok = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "answer", "thread": tid, "request": req_id, "answer": "once" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(ok["reply"], "ok");
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::AnswerPermission { handle: 42, answer: Some(a) } if a == "once"
    )));
}

#[test]
fn in_process_models_efforts_modes_and_commands_catalog_flow() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    // Ask for models -> spawns harness and probes.
    let pending = svc.handle_request(1, true, false, &json!({ "op": "models" }), &mut log);
    assert!(pending.reply.is_none());
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::ProbeModels { .. }))
    );

    let catalog = ModelCatalog {
        supported: true,
        models: vec![
            ModelOption {
                id: "acme/fast".into(),
                name: "Fast".into(),
                provider: Some(("acme".into(), "Acme".into())),
            },
            ModelOption {
                id: "acme/deep".into(),
                name: "Deep".into(),
                provider: Some(("acme".into(), "Acme".into())),
            },
        ],
        default_model: Some("acme/fast".into()),
        modes: vec!["ask-first".into(), "full-access".into(), "plan".into()],
    };
    handle.push_events([
        HarnessEvent::Commands {
            thread_id: None,
            commands: vec![HarnessCommand {
                name: "compact".into(),
                description: "Compact thread".into(),
                hint: None,
            }],
        },
        HarnessEvent::ModelsProbed(Ok(catalog)),
    ]);
    let effects = svc.on_harness_readable(&mut log);
    let reply = effects.replies.iter().find(|r| r.peer_id == 1).unwrap();
    assert_eq!(reply.message["reply"], "models");
    assert_eq!(reply.message["models"].as_array().unwrap().len(), 2);
    assert_eq!(reply.message["steering"], true);

    // Cached commands return immediately.
    let cmds = svc
        .handle_request(2, true, false, &json!({ "op": "commands" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(cmds["known"], true);
    assert_eq!(cmds["commands"][0]["name"], "compact");

    // Efforts probe + cache.
    let eff_req = svc.handle_request(
        3,
        true,
        false,
        &json!({ "op": "efforts", "model": "acme/deep" }),
        &mut log,
    );
    assert!(eff_req.reply.is_none());
    handle.push_event(HarnessEvent::EffortsProbed {
        model: "acme/deep".into(),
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
    });
    let eff_effects = svc.on_harness_readable(&mut log);
    let eff_reply = eff_effects.replies.iter().find(|r| r.peer_id == 3).unwrap();
    assert_eq!(eff_reply.message["efforts"][1]["id"], "high");

    // Start thread with model + effort + mode.
    let tid = svc
        .handle_request(
            4,
            true,
            false,
            &json!({ "op": "send", "text": "think", "model": "acme/deep", "effort": "high", "mode": "plan" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.set_session_effort(
        "s-deep",
        EffortSelector {
            current: "low".into(),
            options: vec![
                EffortOption {
                    id: "low".into(),
                    name: "Low".into(),
                },
                EffortOption {
                    id: "high".into(),
                    name: "High".into(),
                },
            ],
        },
    );
    handle.set_session_mode("s-deep", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-deep".into(),
        afresh: false,
        catalog: None,
        current_model: Some("acme/deep".into()),
    });
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::SetSessionEffort { effort, .. } if effort == "high"
    )));
    handle.push_event(HarnessEvent::EffortSet {
        thread_id: tid.clone(),
        turn: 1,
    });
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::SetSessionMode { mode, .. } if mode == "plan"
    )));
    handle.push_event(HarnessEvent::ModeSet {
        thread_id: tid.clone(),
        turn: Some(1),
    });
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { turn: 1, text, .. } if text == "think"
    )));
}

#[test]
fn in_process_write_behind_journal_recovers_turn_ending_after_sqlite_failure() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "work" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");

    // Block UPDATE on turns via a real SQLite trigger.
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER deny_turn_update BEFORE UPDATE ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();

    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);

    // Even while SQLite failed to persist the ending, `list` and `resume` overlay
    // the journal so peers see `working: false, state: "done"`.
    let listed = svc
        .handle_request(2, true, false, &json!({ "op": "list" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(listed["threads"][0]["working"], false);
    assert_eq!(listed["threads"][0]["state"], "done");

    // Poll timeout is bounded by the write-behind retry interval.
    let timeout = svc.poll_timeout_ms();
    assert!(timeout > 0 && timeout <= 250, "expected retry timeout, got {timeout}");

    // Drop the trigger and wake -> journal flushes to SQLite.
    db.execute_batch("DROP TRIGGER deny_turn_update;").unwrap();
    svc.on_wake(&mut log);

    let db_state: String = db
        .query_row(
            "SELECT state FROM turns WHERE thread_id = ?1 AND turn_number = 1",
            [&tid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(db_state, "done");
}

#[test]
fn in_process_project_move_delivers_thread_history_handoff_and_detaches_old_session() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "plan our app", "cwd": dir.0.to_str().unwrap() }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-old", "ask-first");
    handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: tid.clone(),
            text: "Let's build it.".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: tid.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    // Move the thread to a new project folder.
    let project_path = dir.0.join("my-app");
    let moved = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "make-project", "thread": tid, "path": project_path.to_str().unwrap() }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(moved["reply"], "project-made");
    assert_eq!(moved["created"], true);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::DetachSession { thread_id, .. } if thread_id == &tid
    )));

    // Next turn starts a fresh session in the project folder and carries `<thread-history>`.
    let sent2 = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "scaffold files" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent2["turn"], 2);
    let ensure_calls = handle.take_calls();
    assert!(ensure_calls.iter().any(|c| matches!(
        c,
        RecordedCall::EnsureSession { cwd, existing_session_id: None, .. }
            if cwd == project_path.to_str().unwrap()
    )));

    handle.set_session_mode("s-new", "ask-first");
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-new".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc.on_harness_readable(&mut log);
    let prompt_calls = handle.take_calls();
    let ctx = prompt_calls
        .iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 2,
                context: Some(ctx),
                ..
            } => Some(ctx.clone()),
            _ => None,
        })
        .expect("post-move turn must carry <thread-history> handoff context");
    assert!(ctx.contains("<thread-history>"));
    assert!(ctx.contains("plan our app"));
    assert!(ctx.contains("Let's build it."));
}

#[test]
fn in_process_external_session_discovery_and_on_demand_history_import() {
    let dir = TempDir::new();
    let ext = ExternalSession {
        harness_session_id: "ext-42".into(),
        cwd: dir.0.to_str().unwrap().into(),
        title: Some("Terminal chat".into()),
        created: Some(1_700_000_000),
        updated: Some(1_700_000_100),
        is_subagent: false,
        stamp: None,
    };
    let (discoverer, _shared) = FakeSessionDiscoverer::new(vec![ext]);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), Some(Box::new(discoverer)));

    // Initial wake triggers discovery scan on background thread; wait for result.
    svc.on_wake(&mut log);
    let mut found_thread = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        let effects = svc.on_discovery_ready(&mut log);
        if let Some(b) = effects
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "thread-updated")
        {
            found_thread = Some(b.thread_id.clone());
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let tid = found_thread.expect("discovered thread broadcast");

    // Resuming the unopened thread requests on-demand history load.
    let pending = svc.handle_request(9, true, false, &json!({ "op": "resume", "thread": tid }), &mut log);
    assert!(pending.reply.is_none());

    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::LoadSessionHistory { thread_id, session_id, .. }
            if thread_id == &tid && session_id == "ext-42"
    )));

    handle.push_event(HarnessEvent::HistoryLoaded {
        thread_id: tid.clone(),
        history: SessionHistory {
            turns: vec![ImportedTurn {
                message: "hello from terminal".into(),
                answer: "hello back".into(),
                acts: Vec::new(),
                notes: Vec::new(),
                subagents: Vec::new(),
                origin: None,
            }],
            model: Some("acme/fast".into()),
            effort: None,
            title: Some("Terminal chat".into()),
        },
        catalog: None,
    });
    let effects = svc.on_harness_readable(&mut log);
    let reply = effects.replies.iter().find(|r| r.peer_id == 9).unwrap();
    assert_eq!(reply.message["reply"], "resumed");
    assert_eq!(reply.message["turns"][0]["message"], "hello from terminal");
    assert_eq!(reply.message["turns"][0]["answer"], "hello back");
    assert_eq!(reply.message["model"], "acme/fast");
}

#[test]
fn subagent_waiting_request_queues_active_turn_and_holds_drain_for_every_harness() {
    // ADR 0037: even when a harness can steer and does not strand subagent
    // requests on a fresh prompt (`holds_prompt_during_subagent_request = false`),
    // an outstanding subagent request still queues messages sent during an
    // active turn and holds queue drain until the request is answered.
    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = true;
    caps.holds_prompt_during_subagent_request = false;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "start work" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // Subagent starts and raises a permission request while Turn 1 is still active.
    handle.push_events([
        HarnessEvent::SubagentUpdated {
            thread_id: tid.clone(),
            harness_subagent_id: "sub-1".into(),
            title: Some("Worker".into()),
            state: Some("working".into()),
            error: None,
            from_launcher: false,
        },
        HarnessEvent::PermissionRequested {
            thread_id: tid.clone(),
            harness_subagent_id: Some("sub-1".into()),
            subagent_title: Some("Worker".into()),
            handle: 77,
            harness_call_id: "call-sub-1".into(),
            kind: Some("command".into()),
            title: "Run check".into(),
            detail: None,
            path: None,
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        },
    ]);
    let req_effects = svc.on_harness_readable(&mut log);
    let req_id = req_effects
        .broadcasts
        .iter()
        .find_map(|b| (b.message["event"] == "request").then(|| b.message["request"].as_str().unwrap().to_string()))
        .expect("subagent request broadcast");

    // Sending during the active turn must queue (not steer).
    let queued = svc
        .handle_request(
            2,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "follow up" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued");
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Steer { .. })),
        "must not steer while a subagent request waits"
    );

    // Finishing Turn 1 while the subagent request still waits must hold the queue.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. })),
        "queued message must wait while subagent request is unanswered"
    );

    // Answering the subagent request releases the queued message as Turn 2.
    let answered = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "answer", "thread": tid, "request": req_id, "answer": "once" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(answered["reply"], "ok");
    svc.on_wake(&mut log);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { turn: 2, text, .. } if text == "follow up"
    )));
}

#[test]
fn in_process_stop_drops_queued_messages_and_overdue_stop_kills_tree() {
    let dir = TempDir::new();
    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).unwrap();
    let mut log = Log::open(log_path).unwrap();
    let handle = FakeHarnessHandle::new(full_capabilities());
    // Very short stop timeout so an unanswered Stop becomes overdue quickly.
    let mut svc = Service::new(
        store,
        Some(fake_config()),
        Box::new(handle.factory()),
        None,
        None,
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        Duration::from_millis(20),
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "long turn" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // Queue one message (steer declined -> queued) and send another in-flight steer.
    let _ = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "waiting msg" }),
        &mut log,
    );
    let steer_id = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .unwrap();
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id,
        taken: Err("busy".into()),
    });
    svc.on_harness_readable(&mut log);

    // Stop drops the queued message and asks the harness to cancel.
    let stop_out = svc.handle_request(1, true, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(stop_out.reply.unwrap()["reply"], "ok");
    assert!(
        stop_out
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "queued" && b.message["state"] == "dropped")
    );
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "s-1"))
    );

    // When the harness ignores cancel past stop_timeout, on_wake kills the tree.
    std::thread::sleep(Duration::from_millis(35));
    let woke = svc.on_wake(&mut log);
    assert!(woke.broadcasts.iter().any(|b| b.message["event"] == "stopped"));
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::KilledTree))
    );
}

#[test]
fn in_process_unexpected_harness_exit_interrupts_turn_withdraws_request_and_queues_steer() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "work" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // Open a waiting permission request and an in-flight steer before crash.
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: tid.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 55,
        harness_call_id: "call-crash".into(),
        kind: Some("command".into()),
        title: "Run cmd".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    svc.on_harness_readable(&mut log);

    let steer_out = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "mid-crash steer" }),
        &mut log,
    );
    assert!(steer_out.reply.is_none());

    // Harness crashes unexpectedly.
    handle.push_event(HarnessEvent::Exited);
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.broadcasts.iter().any(|b| b.message["event"] == "interrupted"));
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "request" && b.message["state"] == "withdrawn")
    );
    assert!(
        effects
            .replies
            .iter()
            .any(|r| r.peer_id == 2 && r.message["reply"] == "queued")
    );
}

#[test]
fn in_process_mode_and_model_set_failures_preserve_prior_session_state() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "hello" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.set_session_mode("s-1", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: Some(ModelCatalog {
            supported: true,
            models: vec![
                ModelOption {
                    id: "acme/a".into(),
                    name: "A".into(),
                    provider: None,
                },
                ModelOption {
                    id: "acme/b".into(),
                    name: "B".into(),
                    provider: None,
                },
            ],
            default_model: Some("acme/a".into()),
            modes: vec!["ask-first".into(), "plan".into()],
        }),
        current_model: Some("acme/a".into()),
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    // Attempt to switch mode to `plan` between turns, then fail the RPC.
    let mode_req = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "set-mode", "thread": tid, "mode": "plan" }),
        &mut log,
    );
    assert!(mode_req.reply.is_none());
    // Prior mode must still be `ask-first` before completion.
    assert_eq!(handle.session_current_mode("s-1").as_deref(), Some("ask-first"));

    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: tid.clone(),
        turn: None,
        message: "rejected".into(),
    });
    let mode_effects = svc.on_harness_readable(&mut log);
    assert!(
        mode_effects
            .replies
            .iter()
            .any(|r| r.peer_id == 2 && r.message["reply"] == "error")
    );
    assert_eq!(handle.session_current_mode("s-1").as_deref(), Some("ask-first"));

    // Attempt to switch model to `acme/b` between turns, then fail the RPC.
    let model_req = svc.handle_request(
        3,
        true,
        false,
        &json!({ "op": "set-model", "thread": tid, "model": "acme/b" }),
        &mut log,
    );
    assert!(model_req.reply.is_none());
    assert_eq!(handle.session_current_model("s-1").as_deref(), Some("acme/a"));

    handle.push_event(HarnessEvent::ModelSetFailed {
        thread_id: tid.clone(),
        turn: None,
        message: "model unavailable".into(),
    });
    let model_effects = svc.on_harness_readable(&mut log);
    assert!(
        model_effects
            .replies
            .iter()
            .any(|r| r.peer_id == 3 && r.message["reply"] == "error")
    );
    assert_eq!(handle.session_current_model("s-1").as_deref(), Some("acme/a"));
}

#[test]
fn in_process_steering_checks_before_commit_and_failed_commit_neither_dispatches_nor_replays() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "first" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // 1. Adapter advertises steering globally, but declines steering for this session
    //    (`can_steer == false`): Service queues directly without calling `steer()`.
    handle.set_decline_steer(true);
    let fallback = svc
        .handle_request(
            2,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "queued via can_steer" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(fallback["reply"], "queued");
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Steer { .. })),
        "declining session must never receive steer()"
    );

    // 2. Adapter accepts steering (`can_steer == true`), and SQLite succeeds on BOTH
    //    `INSERT INTO queued` and `UPDATE threads` (`touch_thread`), then fails ONLY
    //    at `COMMIT` via a deferred foreign-key constraint (with UPDATE and DELETE on
    //    `queued` also blocked):
    //    - Transaction rolls back cleanly -> no row committed or resurrected on restart.
    //    - `steer()` is NEVER called because reservation failed to commit.
    handle.set_decline_steer(false);
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch("DELETE FROM queued;").unwrap();
    db.execute_batch(
        "CREATE TABLE commit_blocker_parent (id INTEGER PRIMARY KEY);
         CREATE TABLE commit_blocker_child (
             parent_id INTEGER REFERENCES commit_blocker_parent(id) DEFERRABLE INITIALLY DEFERRED
         );
         CREATE TRIGGER fail_queued_at_commit AFTER INSERT ON queued BEGIN
             INSERT INTO commit_blocker_child(parent_id) VALUES (999);
         END;
         CREATE TRIGGER deny_queued_update BEFORE UPDATE ON queued BEGIN SELECT RAISE(ABORT, 'disk full'); END;
         CREATE TRIGGER deny_queued_delete BEFORE DELETE ON queued BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    let failed = svc
        .handle_request(
            3,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "must not steer or resurrect" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(failed["reply"], "error");
    assert_eq!(failed["code"], "storage-error");
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Steer { .. })),
        "failed steering commit must never dispatch steer() to the harness"
    );
    db.execute_batch(
        "DROP TRIGGER fail_queued_at_commit;\
         DROP TRIGGER deny_queued_update;\
         DROP TRIGGER deny_queued_delete;\
         DROP TABLE commit_blocker_child;\
         DROP TABLE commit_blocker_parent;",
    )
    .unwrap();

    // Reopen SQLite as a fresh Lever startup: no orphaned row may appear.
    let reopened = Store::open(&db_path, unix_now()).unwrap();
    assert!(
        reopened.queued_of(&tid, true).unwrap().is_empty(),
        "failed steering transaction must not leave a row that restart turns into queued"
    );
}

#[test]
fn in_process_first_send_fails_cleanly_when_harness_cannot_honor_thread_mode() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "hello" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();

    // Session opens in `full-access` while Lever's thread starts in `ask-first`.
    handle.set_session_mode("s-1", "full-access");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: Some(ModelCatalog {
            supported: true,
            models: vec![ModelOption {
                id: "acme/a".into(),
                name: "A".into(),
                provider: None,
            }],
            default_model: Some("acme/a".into()),
            modes: vec!["full-access".into()],
        }),
        current_model: Some("acme/a".into()),
    });
    svc.on_harness_readable(&mut log);

    // Service must ask to switch to `ask-first` before sending any prompt.
    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SetSessionMode { mode, turn: Some(1), .. } if mode == "ask-first"
    )));
    assert!(
        !calls.iter().any(|c| matches!(c, RecordedCall::SendPrompt { .. })),
        "prompt must not be sent before the session honors ask-first"
    );

    // Harness rejects `ask-first` -> turn fails clearly and no prompt is sent.
    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: tid.clone(),
        turn: Some(1),
        message: "The harness did not take this thread's mode.".into(),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.broadcasts.iter().any(|b| b.message["event"] == "failed"));
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

fn emit_fake_context_snapshot(
    conn: &mut fulcrum_wire::Connection,
    context_id: u32,
    snap: &serde_json::Value,
    prev_displays: &mut std::collections::HashSet<String>,
    prev_windows: &mut std::collections::HashSet<String>,
) {
    use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_context_v1;
    let workspace = snap["workspace"].as_u64().unwrap_or(1) as u32;
    let active_window = snap["active"].as_str().map(str::to_string);
    let locked = u32::from(snap["locked"].as_bool().unwrap_or(false));
    let pointer_display = snap["pointer_display"].as_str().map(str::to_string);
    fake_wl_send(
        conn,
        context_id,
        crowbar_agent_context_v1::Event::State {
            workspace,
            active_window,
            locked,
            pointer_display,
        },
    );

    let mut next_displays = std::collections::HashSet::new();
    if let Some(arr) = snap["displays"].as_array() {
        for d in arr {
            let name = d["name"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            next_displays.insert(name.clone());
            fake_wl_send(
                conn,
                context_id,
                crowbar_agent_context_v1::Event::Display {
                    name,
                    width: d["width"].as_i64().unwrap_or(1280) as i32,
                    height: d["height"].as_i64().unwrap_or(800) as i32,
                    x: d["x"].as_i64().unwrap_or(0) as i32,
                    y: d["y"].as_i64().unwrap_or(0) as i32,
                    scale: d["scale"].as_u64().unwrap_or(120) as u32,
                },
            );
        }
    }
    for gone in prev_displays.difference(&next_displays) {
        fake_wl_send(
            conn,
            context_id,
            crowbar_agent_context_v1::Event::DisplayRemoved { name: gone.clone() },
        );
    }
    *prev_displays = next_displays;

    let mut next_windows = std::collections::HashSet::new();
    if let Some(arr) = snap["windows"].as_array() {
        for w in arr {
            let id = w["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            next_windows.insert(id.clone());
            let mode = match w["mode"].as_str().unwrap_or("floating") {
                "tiled" => crowbar_agent_context_v1::window_mode::TILED,
                "maximized" => crowbar_agent_context_v1::window_mode::MAXIMIZED,
                "fullscreen" => crowbar_agent_context_v1::window_mode::FULLSCREEN,
                _ => crowbar_agent_context_v1::window_mode::FLOATING,
            };
            let rect = w.get("rect");
            fake_wl_send(
                conn,
                context_id,
                crowbar_agent_context_v1::Event::Window {
                    id,
                    app_id: w["app_id"].as_str().unwrap_or("").to_string(),
                    title: w["title"].as_str().unwrap_or("").to_string(),
                    workspace: w["workspace"].as_u64().unwrap_or(1) as u32,
                    display: w["display"].as_str().map(str::to_string),
                    mode,
                    x: rect.and_then(|r| r["x"].as_i64()).unwrap_or(0) as i32,
                    y: rect.and_then(|r| r["y"].as_i64()).unwrap_or(0) as i32,
                    width: rect.and_then(|r| r["width"].as_i64()).unwrap_or(800) as i32,
                    height: rect.and_then(|r| r["height"].as_i64()).unwrap_or(600) as i32,
                    attention: u32::from(w["attention"].as_bool().unwrap_or(false)),
                    thread: w["thread"].as_str().map(str::to_string),
                },
            );
        }
    }
    for gone in prev_windows.difference(&next_windows) {
        fake_wl_send(
            conn,
            context_id,
            crowbar_agent_context_v1::Event::WindowClosed { id: gone.clone() },
        );
    }
    *prev_windows = next_windows;

    fake_wl_send(conn, context_id, crowbar_agent_context_v1::Event::Done);
}

struct FakeFulcrum {
    sock: PathBuf,
    snapshot: std::sync::Arc<std::sync::Mutex<serde_json::Value>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeFulcrum {
    fn start(dir: &std::path::Path, initial: serde_json::Value) -> Self {
        Self::start_at(dir.join("fulcrum-wl"), initial)
    }

    fn start_at(sock: PathBuf, initial: serde_json::Value) -> Self {
        use fulcrum_wire::protocol::{
            crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_thread_socket_v1},
            wayland::{wl_callback, wl_display, wl_registry},
        };
        use fulcrum_wire::{ArgReader, Connection};
        use std::os::unix::net::UnixListener;
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };

        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind fake fulcrum wayland socket");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let threads_dir = sock.parent().unwrap().join("fake-threads");
        std::fs::create_dir_all(&threads_dir).expect("create fake threads dir");
        let snapshot = Arc::new(Mutex::new(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let snap_ref = Arc::clone(&snapshot);
        let stop_ref = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut next_sock = 0u32;
            while !stop_ref.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let Ok(mut conn) = Connection::new(stream) else {
                            continue;
                        };
                        let mut registry_id = 0u32;
                        let mut manager_id = 0u32;
                        let mut context_id = 0u32;
                        let mut prev_displays = std::collections::HashSet::new();
                        let mut prev_windows = std::collections::HashSet::new();
                        while let Some(msg) = fake_wl_next(&mut conn, &stop_ref) {
                            let mut reader = ArgReader::new(&msg.body, conn.fds());
                            let obj = msg.header.object;
                            if obj == 1 {
                                if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                                    match req {
                                        wl_display::Request::GetRegistry { registry } => {
                                            registry_id = registry.0;
                                            fake_wl_send(
                                                &mut conn,
                                                registry_id,
                                                wl_registry::Event::Global {
                                                    name: 1,
                                                    interface: crowbar_agent_manager_v1::NAME.into(),
                                                    version: 1,
                                                },
                                            );
                                            fake_wl_send(
                                                &mut conn,
                                                registry_id,
                                                wl_registry::Event::Global {
                                                    name: 2,
                                                    interface: crowbar_agent_context_v1::NAME.into(),
                                                    version: 1,
                                                },
                                            );
                                        }
                                        wl_display::Request::Sync { callback } => {
                                            fake_wl_send(
                                                &mut conn,
                                                callback.0,
                                                wl_callback::Event::Done { callback_data: 0 },
                                            );
                                        }
                                    }
                                }
                            } else if obj == registry_id {
                                if let Ok(wl_registry::Request::Bind { id, .. }) =
                                    wl_registry::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    if id.interface == crowbar_agent_manager_v1::NAME {
                                        manager_id = id.id;
                                    } else if id.interface == crowbar_agent_context_v1::NAME {
                                        context_id = id.id;
                                        let snap = snap_ref.lock().unwrap().clone();
                                        emit_fake_context_snapshot(
                                            &mut conn,
                                            context_id,
                                            &snap,
                                            &mut prev_displays,
                                            &mut prev_windows,
                                        );
                                    }
                                }
                            } else if obj == manager_id {
                                if let Ok(crowbar_agent_manager_v1::Request::CreateThreadSocket { id, .. }) =
                                    crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    next_sock += 1;
                                    let sp = threads_dir.join(format!("t-{next_sock}"));
                                    let _ = std::fs::remove_file(&sp);
                                    let _ = UnixListener::bind(&sp);
                                    fake_wl_send(
                                        &mut conn,
                                        id.0,
                                        crowbar_thread_socket_v1::Event::Ready {
                                            path: sp.to_string_lossy().into_owned(),
                                        },
                                    );
                                }
                            } else if obj == context_id
                                && let Ok(crowbar_agent_context_v1::Request::Refresh) =
                                    crowbar_agent_context_v1::Request::decode(msg.header.opcode, &mut reader)
                            {
                                let snap = snap_ref.lock().unwrap().clone();
                                emit_fake_context_snapshot(
                                    &mut conn,
                                    context_id,
                                    &snap,
                                    &mut prev_displays,
                                    &mut prev_windows,
                                );
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            sock,
            snapshot,
            stop,
            thread: Some(thread),
        }
    }

    fn set(&self, next: serde_json::Value) {
        *self.snapshot.lock().unwrap() = next;
    }
}

impl Drop for FakeFulcrum {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::os::unix::net::UnixStream::connect(&self.sock);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.sock);
    }
}

fn build_service_with_fulcrum(
    dir: &TempDir,
    caps: HarnessCapabilities,
    fulcrum_socket: PathBuf,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).expect("open real sqlite store");
    let log = Log::open(log_path).expect("open log");
    let handle = FakeHarnessHandle::new(caps);
    let mut svc = Service::new(
        store,
        Some(fake_config()),
        Box::new(handle.factory()),
        None,
        Some(fulcrum_socket),
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    let runtime_dir = dir.0.join("runtime");
    std::fs::create_dir_all(&runtime_dir).expect("create test runtime dir");
    svc.set_capture_runtime_dir_for_test(runtime_dir);
    (svc, handle, log, db_path)
}

/// Waits for Lever's off-loop `CaptureWorker` wake pipe and drains completed
/// captures through `Service::on_capture_ready`.
fn wait_capture(svc: &mut Service, log: &mut Log) -> crowbar_lever::service::Effects {
    let fd = svc
        .capture_worker_fd()
        .expect("capture worker fd must be active for Wayland captures");
    let mut pfd = [libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    let ready = crowbar_lever::sys::poll(&mut pfd, 5000).expect("poll capture worker fd");
    assert!(
        ready > 0 && pfd[0].revents & libc::POLLIN != 0,
        "timed out waiting for off-loop capture worker"
    );
    svc.on_capture_ready(log)
}

/// Sends a request to `svc`; when it triggers an off-loop capture (returns
/// `reply: None` and no inline `share-request` broadcast), waits on the worker
/// wake pipe and returns `peer_id`'s completed reply + broadcasts.
fn request_with_capture(
    svc: &mut Service,
    peer_id: u64,
    is_person: bool,
    is_tool: bool,
    value: &serde_json::Value,
    log: &mut Log,
) -> (
    Option<serde_json::Value>,
    Vec<crowbar_lever::service::Broadcast>,
    Vec<crowbar_lever::service::PeerReply>,
) {
    let out = svc.handle_request(peer_id, is_person, is_tool, value, log);
    let paused_for_card = out.broadcasts.iter().any(|b| b.message["event"] == "share-request");
    if out.reply.is_some() || paused_for_card {
        return (out.reply, out.broadcasts, svc.take_peer_replies());
    }
    let eff = wait_capture(svc, log);
    let mut broadcasts = out.broadcasts;
    broadcasts.extend(eff.broadcasts);
    let mut my_reply = None;
    let mut other_replies = Vec::new();
    for r in eff.replies {
        if r.peer_id == peer_id && my_reply.is_none() {
            my_reply = Some(r.message);
        } else {
            other_replies.push(r);
        }
    }
    (my_reply, broadcasts, other_replies)
}

fn decode_base64_for_test(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            other => panic!("unexpected base64 byte {other}"),
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1u32 << bits) - 1;
        }
    }
    out
}

fn decode_png_dims(b64: &str) -> (u32, u32) {
    assert!(b64.starts_with("iVBORw0KGgo"), "expected PNG base64 header");
    let raw = decode_base64_for_test(b64);
    assert!(raw.starts_with(b"\x89PNG\r\n\x1a\n"), "expected PNG magic");
    let decoder = png::Decoder::new(std::io::Cursor::new(raw));
    let reader = decoder.read_info().expect("valid PNG");
    (reader.info().width, reader.info().height)
}

/// Builds two `width x height` BGRA buffers that are identical across all rows
/// except the last pixel, filled with deterministic high-entropy pixels so
/// their PNG encodings share a `>= 4096`-byte base64 prefix yet differ at the
/// tail.
fn make_shared_prefix_bgra_pair(width: u32, height: u32) -> (Vec<u8>, Vec<u8>) {
    let mut a = vec![0u8; (width * height * 4) as usize];
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for px in a.as_chunks_mut::<4>().0 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        px[0] = (state >> 24) as u8;
        px[1] = (state >> 32) as u8;
        px[2] = (state >> 40) as u8;
        px[3] = 255;
    }
    let mut b = a.clone();
    let len = b.len();
    b[len - 4] ^= 0xff;
    b[len - 3] ^= 0x55;
    b[len - 2] ^= 0xaa;
    (a, b)
}

fn enriched_snapshot_a() -> serde_json::Value {
    json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x1",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            {
                "id": "0x1",
                "app_id": "foot",
                "title": "shell",
                "workspace": 1,
                "display": "DP-1",
                "mode": "floating",
                "rect": { "x": 48, "y": 48, "width": 800, "height": 600 },
                "attention": false
            },
            {
                "id": "0x2",
                "app_id": "com.crowbaros.Files",
                "title": "Home",
                "workspace": 2,
                "display": "DP-1",
                "mode": "tiled",
                "rect": { "x": 0, "y": 24, "width": 640, "height": 900 },
                "attention": false
            }
        ],
        "displays": [
            { "name": "DP-1", "width": 1280, "height": 960, "x": 0, "y": 0, "scale": 120 }
        ]
    })
}

fn finish_turn(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread_id: &str, turn: u64) {
    handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: thread_id.into(),
            text: format!("ok-{turn}"),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread_id.into(),
            turn,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(log);
}

#[test]
fn desktop_context_baseline_unchanged_and_delta_across_turns_and_steers() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Turn 1 from drawer: sends lean baseline with window IDs and no displays.
    let out1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "turn 1" }), &mut log);
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    let prompt1 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 1 prompt");
    let prompt1_text = prompt1.expect("turn 1 baseline context");
    assert!(prompt1_text.contains("<desktop-context>"), "{prompt1_text}");
    assert!(prompt1_text.contains("shell (id: 0x1, app_id: foot)"), "{prompt1_text}");
    assert!(
        prompt1_text.contains("Home (id: 0x2, app_id: com.crowbaros.Files)"),
        "{prompt1_text}"
    );
    assert!(
        !prompt1_text.contains("DP-1"),
        "baseline must omit displays: {prompt1_text}"
    );
    assert!(
        !prompt1_text.contains("floating"),
        "baseline must omit modes: {prompt1_text}"
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // Turn 2 with unchanged ambient state (even when display/mode/rect/attention/pointer_display change):
    // sends NO <desktop-context> and records NULL in SQLite.
    let mut enriched_only = enriched_snapshot_a();
    enriched_only["pointer_display"] = json!("HDMI-A-1");
    enriched_only["windows"][0]["mode"] = json!("maximized");
    enriched_only["windows"][0]["attention"] = json!(true);
    fulcrum.set(enriched_only);

    let out2 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 2" }),
        &mut log,
    );
    assert!(
        !out2.broadcasts.iter().any(|b| b.message["event"] == "turn-context"),
        "unchanged turn must not emit turn-context"
    );
    let prompt2 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 2 prompt");
    assert!(
        prompt2.is_none(),
        "unchanged turn must omit <desktop-context>: {prompt2:?}"
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);

    // Verify SQLite stored NULL for Turn 2 context.
    let check_store = Store::open(&db_path, unix_now()).unwrap();
    let rec = check_store.get_thread(&tid).unwrap().unwrap();
    assert!(rec.turns[0].context.is_some());
    assert!(rec.turns[1].context.is_none(), "turn 2 context in SQLite must be NULL");

    // Turn 3 with desktop changes (workspace switch, opened, closed, retitled, active changed):
    // sends compact delta only.
    fulcrum.set(json!({
        "reply": "snapshot",
        "workspace": 2,
        "active": "0x3",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "vim", "workspace": 1 },
            { "id": "0x3", "app_id": "com.crowbaros.Editor", "title": "main.rs", "workspace": 2 }
        ],
        "displays": [
            { "name": "DP-1", "width": 1280, "height": 960, "x": 0, "y": 0, "scale": 120 }
        ]
    }));
    let out3 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 3" }),
        &mut log,
    );
    let ctx3 = out3
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "turn-context")
        .expect("turn 3 turn-context event");
    assert!(ctx3.message["context"]["delta"].is_object());
    let prompt3 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 3 prompt")
        .expect("turn 3 delta context");
    assert!(prompt3.contains("Desktop context delta"), "{prompt3}");
    assert!(prompt3.contains("Workspace: 1 -> 2"), "{prompt3}");
    assert!(
        prompt3.contains("Active window: main.rs (id: 0x3, app_id: com.crowbaros.Editor)"),
        "{prompt3}"
    );
    assert!(prompt3.contains("Opened:\n- Workspace 2: main.rs"), "{prompt3}");
    assert!(prompt3.contains("Closed:\n- Workspace 2: Home"), "{prompt3}");
    assert!(
        prompt3.contains("Retitled:\n- Workspace 1: \"shell\" -> \"vim\""),
        "{prompt3}"
    );

    // Steer 1 while Turn 3 is running with unchanged desktop: no <desktop-context>, NULL in SQLite.
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer unchanged" }),
        &mut log,
    );
    let (steer_id_1, steer_ctx_1) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 1 call");
    assert!(
        steer_ctx_1.is_none(),
        "unchanged steer must omit context: {steer_ctx_1:?}"
    );
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id_1,
        taken: Ok(()),
    });
    svc.on_harness_readable(&mut log);

    // Steer 2 while Turn 3 is running with a newly moved window: sends compact delta & updates last-seen.
    fulcrum.set(json!({
        "reply": "snapshot",
        "workspace": 2,
        "active": "0x3",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "vim", "workspace": 2 },
            { "id": "0x3", "app_id": "com.crowbaros.Editor", "title": "main.rs", "workspace": 2 }
        ],
        "displays": []
    }));
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer moved" }),
        &mut log,
    );
    let (steer_id_2, steer_ctx_2) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 2 call");
    let steer_ctx_2 = steer_ctx_2.expect("moved steer carries delta");
    assert!(
        steer_ctx_2.contains("Moved:\n- Workspace 1 -> 2: vim (id: 0x1, app_id: foot)"),
        "{steer_ctx_2}"
    );
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id_2,
        taken: Ok(()),
    });
    svc.on_harness_readable(&mut log);
    finish_turn(&mut svc, &handle, &mut log, &tid, 3);

    // Verify steers.context in SQLite: NULL for unchanged steer, delta JSON for changed steer.
    let rec = check_store.get_thread(&tid).unwrap().unwrap();
    assert_eq!(rec.turns[2].steered.len(), 2);
    assert!(rec.turns[2].steered[0].context.is_none());
    assert!(rec.turns[2].steered[1].context.is_some());

    // Turn 4 with same desktop as Steer 2: unchanged -> no <desktop-context>!
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 4" }),
        &mut log,
    );
    let prompt4 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 4 prompt");
    assert!(
        prompt4.is_none(),
        "turn 4 after accepted steer must omit context: {prompt4:?}"
    );
}

#[test]
fn queued_message_computes_ambient_delta_at_drain_time_and_terminal_stays_pull_only() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc, handle, mut log, db_path) = build_service_with_fulcrum(&dir, caps, fulcrum.sock.clone());

    // Turn 1 from drawer (baseline State A).
    let out1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "t1" }), &mut log);
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // Queue a drawer message while desktop is STILL State A (no change yet).
    let q_out = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "queued from drawer" }),
        &mut log,
    );
    assert_eq!(q_out.reply.unwrap()["reply"], "queued");

    // Also queue a terminal message behind it.
    let q_term = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "queued from terminal" }),
        &mut log,
    );
    assert_eq!(q_term.reply.unwrap()["reply"], "queued");

    // Before Turn 1 finishes, desktop opens a new window 0x9.
    fulcrum.set(json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x9",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x2", "app_id": "com.crowbaros.Files", "title": "Home", "workspace": 2 },
            { "id": "0x9", "app_id": "com.crowbaros.Calc", "title": "Calculator", "workspace": 1 }
        ],
        "displays": []
    }));

    // Finishing Turn 1 drains the drawer-queued message as Turn 2, computing a fresh delta at drain time!
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    let prompt2 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 2, context, text, ..
            } => Some((context, text)),
            _ => None,
        })
        .expect("drained turn 2 prompt");
    assert_eq!(prompt2.1, "queued from drawer");
    let ctx2 = prompt2.0.expect("drain-time delta for newly opened Calculator");
    assert!(
        ctx2.contains("Calculator (id: 0x9, app_id: com.crowbaros.Calc)"),
        "{ctx2}"
    );

    // Change desktop again before Turn 2 finishes; terminal-queued Turn 3 must still carry NO ambient context!
    fulcrum.set(json!({
        "reply": "snapshot",
        "workspace": 3,
        "active": null,
        "locked": false,
        "windows": [],
        "displays": []
    }));
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);
    let prompt3 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 3, context, text, ..
            } => Some((context, text)),
            _ => None,
        })
        .expect("drained turn 3 prompt");
    assert_eq!(prompt3.1, "queued from terminal");
    assert!(
        prompt3.0.is_none(),
        "terminal queued message must not push ambient context"
    );

    let check_store = Store::open(&db_path, unix_now()).unwrap();
    let rec = check_store.get_thread(&tid).unwrap().unwrap();
    assert!(rec.turns[1].context.is_some());
    assert!(rec.turns[2].context.is_none());
}

#[test]
fn desktop_context_mcp_tool_returns_full_enriched_state_and_updates_session_baseline() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Drawer Turn 1 sends baseline State A.
    let out1 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "check desktop" }),
        &mut log,
    );
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // Extract MCP auth and session token provided to the harness.
    let servers = handle.mcp_servers_for(&tid);
    let auth = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_AUTH)
        .unwrap()
        .1
        .clone();
    let session_tok = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_SESSION)
        .unwrap()
        .1
        .clone();

    // Desktop changes mid-turn (new window + displays + pointer_display + geometry/mode/attention).
    fulcrum.set(json!({
        "reply": "snapshot",
        "workspace": 2,
        "active": "0x5",
        "locked": false,
        "pointer_display": "HDMI-A-1",
        "windows": [
            {
                "id": "0x5",
                "app_id": "com.crowbaros.Viewer",
                "title": "photo.png",
                "workspace": 2,
                "display": "HDMI-A-1",
                "mode": "fullscreen",
                "rect": { "x": 1280, "y": 0, "width": 1920, "height": 1080 },
                "attention": true
            }
        ],
        "displays": [
            { "name": "DP-1", "width": 1280, "height": 960, "x": 0, "y": 0, "scale": 120 },
            { "name": "HDMI-A-1", "width": 1920, "height": 1080, "x": 1280, "y": 0, "scale": 180 }
        ]
    }));

    // Harness calls `desktop_context` MCP tool -> returns full enriched JSON.
    let mcp_out = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    let mcp_reply = mcp_out.reply.unwrap();
    assert_eq!(mcp_reply["reply"], "mcp-result");
    assert_eq!(mcp_reply["ok"], true, "{mcp_reply}");
    let payload: serde_json::Value = serde_json::from_str(mcp_reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["workspace"], 2);
    assert_eq!(payload["pointer_display"], "HDMI-A-1");
    assert_eq!(payload["locked"], false);
    assert_eq!(payload["displays"].as_array().unwrap().len(), 2);
    assert_eq!(payload["windows"][0]["id"], "0x5");
    assert_eq!(payload["windows"][0]["display"], "HDMI-A-1");
    assert_eq!(payload["windows"][0]["mode"], "fullscreen");
    assert_eq!(payload["windows"][0]["rect"]["width"], 1920);
    assert_eq!(payload["windows"][0]["attention"], true);

    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // Turn 2 from drawer while desktop is still at that exact state:
    // omitted because `desktop_context` updated the session's last-seen snapshot!
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "next turn" }),
        &mut log,
    );
    let prompt2 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 2 prompt");
    assert!(
        prompt2.is_none(),
        "turn after MCP desktop_context with no further changes must omit context: {prompt2:?}"
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);

    // Terminal (`is_person = true`) thread gets NO ambient push, yet CAN call `desktop_context` via MCP!
    let term_out = svc.handle_request(2, true, false, &json!({ "op": "send", "text": "from cli" }), &mut log);
    let term_tid = term_out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &term_tid, "s-term", "ask-first");
    let term_prompt = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { thread_id, context, .. } if thread_id == term_tid => Some(context),
            _ => None,
        })
        .expect("terminal prompt");
    assert!(term_prompt.is_none(), "terminal send must carry no ambient context");

    let term_servers = handle.mcp_servers_for(&term_tid);
    let term_auth = term_servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_AUTH)
        .unwrap()
        .1
        .clone();
    let term_session_tok = term_servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_SESSION)
        .unwrap()
        .1
        .clone();
    let term_mcp = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": term_auth,
            "session": term_session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(term_mcp.reply.unwrap()["ok"], true);
    finish_turn(&mut svc, &handle, &mut log, &term_tid, 1);

    let check_store = Store::open(&db_path, unix_now()).unwrap();
    let term_rec = check_store.get_thread(&term_tid).unwrap().unwrap();
    assert!(term_rec.turns[0].context.is_none());
}

#[test]
fn desktop_context_resets_to_baseline_after_project_handoff_and_lever_restart() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Turn 1 sends baseline State A.
    let out1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // Move thread to a project folder (session reset + handoff).
    let proj_dir = dir.0.join("demo-proj");
    let mp = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "make-project", "thread": tid, "path": proj_dir.to_str().unwrap() }),
        &mut log,
    );
    assert_eq!(mp.reply.unwrap()["reply"], "project-made");

    // Next turn on unchanged desktop MUST send a fresh lean baseline (not omitted, not delta)!
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "after handoff" }),
        &mut log,
    );
    handle.set_session_mode("s-2", "ask-first");
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-2".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc.on_harness_readable(&mut log);
    let prompt2 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 2 prompt")
        .expect("baseline after project handoff");
    assert!(prompt2.contains("<desktop-context>"), "{prompt2}");
    assert!(
        !prompt2.contains("Desktop context delta"),
        "expected fresh baseline, not delta: {prompt2}"
    );
    assert!(prompt2.contains("shell (id: 0x1, app_id: foot)"), "{prompt2}");
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);

    // Simulate Lever restart: drop Service, open fresh Service on the same SQLite DB.
    drop(svc);
    let store2 = Store::open(&db_path, unix_now()).unwrap();
    let handle2 = FakeHarnessHandle::new(full_capabilities());
    let mut svc2 = Service::new(
        store2,
        Some(fake_config()),
        Box::new(handle2.factory()),
        None,
        Some(fulcrum.sock.clone()),
        dir.0.join("tool2.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    let _ = svc2.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "after lever restart" }),
        &mut log,
    );
    drive_init_and_session(&mut svc2, &handle2, &mut log, &tid, "s-2", "ask-first");
    let prompt3 = handle2
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 3 prompt")
        .expect("baseline after Lever restart");
    assert!(prompt3.contains("<desktop-context>"), "{prompt3}");
    assert!(
        !prompt3.contains("Desktop context delta"),
        "expected fresh baseline after restart: {prompt3}"
    );
    assert!(prompt3.contains("shell (id: 0x1, app_id: foot)"), "{prompt3}");
}

#[test]
fn concurrent_in_flight_steers_and_failed_turn_retries_keep_desktop_context_coherent() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Turn 1 starts at State A, then fails before answering (e.g. provider error).
    let out1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "try 1" }), &mut log);
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed("529 overloaded".into()),
    });
    svc.on_harness_readable(&mut log);

    // Retry on unchanged State A MUST still send a fresh lean baseline.
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "try 2" }),
        &mut log,
    );
    let retry_ctx = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { context, .. } => Some(context),
            _ => None,
        })
        .expect("retry prompt")
        .expect("retry after failed turn carries baseline");
    assert!(retry_ctx.contains("<desktop-context>"), "{retry_ctx}");
    assert!(!retry_ctx.contains("Desktop context delta"), "{retry_ctx}");

    // While Turn 2 is in flight (confirmed State A), desktop opens window X (State B).
    let state_b = json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x3",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x2", "app_id": "com.crowbaros.Files", "title": "Home", "workspace": 2 },
            { "id": "0x3", "app_id": "com.crowbaros.Editor", "title": "win-x", "workspace": 1 }
        ],
        "displays": []
    });
    fulcrum.set(state_b.clone());
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer 1" }),
        &mut log,
    );
    let (steer1, ctx1) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 1");
    assert!(ctx1.as_deref().unwrap().contains("win-x"));

    // Before Steer 1 settles, window Y also opens (State C) and Steer 2 arrives.
    // Because Steer 1 is not yet confirmed, Steer 2 diffs against confirmed State A
    // and carries BOTH win-x and win-y.
    let state_c = json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x4",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x2", "app_id": "com.crowbaros.Files", "title": "Home", "workspace": 2 },
            { "id": "0x3", "app_id": "com.crowbaros.Editor", "title": "win-x", "workspace": 1 },
            { "id": "0x4", "app_id": "com.crowbaros.Calc", "title": "win-y", "workspace": 1 }
        ],
        "displays": []
    });
    fulcrum.set(state_c.clone());
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer 2" }),
        &mut log,
    );
    let (steer2, ctx2) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 2");
    let ctx2 = ctx2.expect("steer 2 carries fresh lean baseline while steer 1 is in flight");
    assert!(!ctx2.contains("Desktop context delta"), "must be baseline: {ctx2}");
    assert!(ctx2.contains("win-x"), "steer 2 must include win-x: {ctx2}");
    assert!(ctx2.contains("win-y"), "steer 2 must include win-y: {ctx2}");

    // Steer 1 is REJECTED (queued behind turn 2) while Steer 2 is ACCEPTED.
    // The harness received both win-x and win-y on Steer 2, and confirmed state is now C.
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer1,
        taken: Err("busy".into()),
    });
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer2,
        taken: Ok(()),
    });
    svc.on_harness_readable(&mut log);

    // Finish Turn 2: queued Steer 1 drains as Turn 3 at State C. Because Steer 1
    // and Steer 2 overlapped in flight (ambiguous harness application order),
    // Lever invalidated the cached snapshot and re-baselines cleanly on Turn 3.
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);
    let drained_prompt = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { text, context, .. } if text == "steer 1" => Some(context),
            _ => None,
        })
        .expect("queued steer 1 drained as turn 3")
        .expect("turn 3 after overlapping steers re-baselines cleanly");
    assert!(
        !drained_prompt.contains("Desktop context delta"),
        "expected fresh baseline after overlapping steers: {drained_prompt}"
    );
    assert!(drained_prompt.contains("win-x") && drained_prompt.contains("win-y"));

    // Now while Turn 3 is in flight (empty queue, confirmed State C):
    // test MCP pull between steer dispatch and ack, AND reversed steer acknowledgements.
    let servers = handle.mcp_servers_for(&tid);
    let auth = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_AUTH)
        .unwrap()
        .1
        .clone();
    let session_tok = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_SESSION)
        .unwrap()
        .1
        .clone();

    fulcrum.set(state_b);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer 3" }),
        &mut log,
    );
    let steer3 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("steer 3");

    // MCP pull happens while Steer 3 (State B) is in flight, observing State C.
    // Because the harness may apply the pending steer after the tool result,
    // Lever invalidates the cache instead of caching State C, and late Steer 3
    // ack cannot reinstate State B.
    fulcrum.set(state_c);
    let mcp_out = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(mcp_out.reply.unwrap()["ok"], true);

    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer3,
        taken: Ok(()),
    });
    svc.on_harness_readable(&mut log);

    // Next steer (Steer 4 at State A) sends a fresh lean baseline because the
    // steer/MCP overlap invalidated the cached snapshot.
    fulcrum.set(enriched_snapshot_a());
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer 4" }),
        &mut log,
    );
    let (steer4, ctx4) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 4");
    let ctx4 = ctx4.expect("steer 4 after steer/MCP overlap must re-baseline");
    assert!(
        !ctx4.contains("Desktop context delta"),
        "expected fresh baseline after steer/MCP overlap: {ctx4}"
    );

    // Overlapping Steer 5 (State D) while Steer 4 is in flight, followed by an
    // MCP pull at State A BEFORE either steer settles: the MCP pull must NOT
    // repopulate the cache at State A while overlapping steers remain pending.
    let state_d = json!({
        "reply": "snapshot",
        "workspace": 3,
        "active": "0x4",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x4", "app_id": "com.crowbaros.Calc", "title": "win-y", "workspace": 3 }
        ],
        "displays": []
    });
    fulcrum.set(state_d);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer 5" }),
        &mut log,
    );
    let steer5 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("steer 5");

    fulcrum.set(enriched_snapshot_a());
    let mcp_overlap = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(mcp_overlap.reply.unwrap()["ok"], true);

    // Settle in reverse: steer5 (State D) first, then steer4 (State A).
    // Even though the MCP pull observed State A while both steers were pending,
    // Lever kept the cache invalidated so Turn 4 at State A still sends a fresh
    // lean baseline instead of omitting context.
    for steer in [steer5, steer4] {
        handle.push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
    }
    svc.on_harness_readable(&mut log);

    // Finish Turn 3; Turn 4 at State A sends a fresh lean baseline (self-healing).
    finish_turn(&mut svc, &handle, &mut log, &tid, 3);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 4" }),
        &mut log,
    );
    let prompt4 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { turn: 4, context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 4 prompt")
        .expect("turn 4 after overlapping steers + MCP pull must re-baseline cleanly");
    assert!(
        !prompt4.contains("Desktop context delta"),
        "expected fresh baseline after overlapping steers + MCP pull: {prompt4}"
    );
    assert!(prompt4.contains("Workspace: 1"), "{prompt4}");

    // Deleting a thread while a steer is still pending after the turn finishes
    // must be refused with `working` so a late steer ack cannot revive a deleted
    // thread's context cache or broadcast `steered` after `deleted`.
    fulcrum.set(enriched_snapshot_a());
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "pending steer before delete" }),
        &mut log,
    );
    let late_steer = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("pending steer");
    // Turn 4 finishes while `late_steer` is still unanswered.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 4,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    let del_refused = svc.handle_request(1, false, false, &json!({ "op": "delete", "thread": tid }), &mut log);
    assert_eq!(del_refused.reply.unwrap()["code"], "working");
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: late_steer,
        taken: Err("turn ended".into()),
    });
    svc.on_harness_readable(&mut log);
}

#[test]
fn stop_before_dispatch_and_cancelled_turn_keep_desktop_context_truthful() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // 1. Send Turn 1 and stop BEFORE SessionReady / prompt dispatch.
    let out1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "wait" }), &mut log);
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    assert!(
        !out1.broadcasts.iter().any(|b| b.message["event"] == "turn-context"),
        "turn waiting for init/session must not publish context before dispatch"
    );
    let msg1 = out1
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "message")
        .unwrap();
    assert!(msg1.message.get("context").is_none());

    let stop_out = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(stop_out.reply.unwrap()["reply"], "ok");
    let check_store = Store::open(&db_path, unix_now()).unwrap();
    let rec1 = check_store.get_thread(&tid).unwrap().unwrap();
    assert_eq!(rec1.turns[0].state, "stopped");
    assert!(
        rec1.turns[0].context.is_none(),
        "turn stopped before dispatch must leave turns.context NULL in SQLite"
    );

    // 2. Turn 2 dispatches its prompt (publishes turn-context and saves baseline),
    //    then ends as TurnOutcome::Stopped (cancelled before harness may have consumed it).
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "cancel in flight" }),
        &mut log,
    );
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.set_session_mode("s-1", "ask-first");
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    let ready_effects = svc.on_harness_readable(&mut log);
    assert!(
        ready_effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "turn-context" && b.message["turn"] == 2),
        "dispatch must broadcast turn-context"
    );
    handle.take_calls();
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    svc.on_harness_readable(&mut log);

    // 3. Turn 3 on unchanged State A MUST send a fresh lean baseline (not empty).
    let out3 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "after stop" }),
        &mut log,
    );
    assert!(
        out3.broadcasts
            .iter()
            .any(|b| b.message["event"] == "turn-context" && b.message["turn"] == 3),
        "turn after cancelled turn must publish fresh baseline context"
    );
    let prompt3 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { turn: 3, context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 3 prompt")
        .expect("turn 3 after TurnOutcome::Stopped must carry baseline");
    assert!(prompt3.contains("<desktop-context>"), "{prompt3}");
    assert!(!prompt3.contains("Desktop context delta"), "{prompt3}");
}

#[test]
fn desktop_context_mcp_subagent_isolation_and_error_paths() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let out1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "start" }), &mut log);
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-main", "ask-first");
    handle.take_calls();

    let servers = handle.mcp_servers_for(&tid);
    let auth = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_AUTH)
        .unwrap()
        .1
        .clone();
    let session_tok = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_SESSION)
        .unwrap()
        .1
        .clone();

    // Non-empty arguments are refused.
    let bad_args = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": { "extra": 1 }
        }),
        &mut log,
    );
    assert_eq!(bad_args.reply.unwrap()["ok"], false);

    // Start a live subagent on the thread.
    handle.register_subagent("s-sub", None);
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "s-sub".into(),
        title: Some("Inspector".into()),
        state: Some("working".into()),
        error: None,
        from_launcher: false,
    });
    svc.on_harness_readable(&mut log);

    // Desktop moves to Workspace 2 while Turn 1 and the subagent are active.
    let state_b = json!({
        "reply": "snapshot",
        "workspace": 2,
        "active": "0x2",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x2", "app_id": "com.crowbaros.Files", "title": "Home", "workspace": 2 }
        ],
        "displays": []
    });
    fulcrum.set(state_b);

    // 1. Subagent calls desktop_context via `_meta` session -> succeeds with compact JSON,
    //    and MUST NOT advance the parent session's ambient baseline.
    let sub_call = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "meta_session": "s-sub",
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    let sub_reply = sub_call.reply.unwrap();
    assert_eq!(sub_reply["ok"], true, "{sub_reply}");
    let sub_text = sub_reply["text"].as_str().unwrap();
    assert!(!sub_text.contains('\n'), "MCP JSON should be compact: {sub_text}");

    // 2. Token-only fallback (no meta_session) while a subagent is working also
    //    succeeds and MUST NOT advance the parent session's baseline.
    let tok_call = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(tok_call.reply.unwrap()["ok"], true);

    // Finish subagent and Turn 1; Turn 2 MUST still send the Workspace 1 -> 2 delta!
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "s-sub".into(),
        title: Some("Inspector".into()),
        state: Some("done".into()),
        error: None,
        from_launcher: false,
    });
    svc.on_harness_readable(&mut log);
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // Calling desktop_context when no turn/subagent is active fails cleanly.
    let idle_call = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(idle_call.reply.unwrap()["ok"], false);

    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 2" }),
        &mut log,
    );
    let prompt2 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { turn: 2, context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 2 prompt")
        .expect("parent turn 2 must still receive delta after subagent pulls");
    assert!(prompt2.contains("Workspace: 1 -> 2"), "{prompt2}");

    // Missing/unreachable Fulcrum returns a clean MCP error while turn 2 is active.
    drop(fulcrum);
    let no_fulcrum = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(no_fulcrum.reply.unwrap()["ok"], false);

    // Stopped turn rejects desktop_context.
    let _ = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    let stopped_call = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(stopped_call.reply.unwrap()["ok"], false);
}

#[test]
fn overlapping_accepted_steers_with_reverted_window_send_fresh_baseline() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Turn 1 establishes confirmed State A (windows 0x1, 0x2 — no win-x).
    let out1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "start" }), &mut log);
    let tid = out1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();

    // Case 1: win-x opens (State B) -> Steer 1 sends delta opening win-x.
    let state_b = json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x3",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x2", "app_id": "com.crowbaros.Files", "title": "Home", "workspace": 2 },
            { "id": "0x3", "app_id": "com.crowbaros.Editor", "title": "win-x", "workspace": 1 }
        ],
        "displays": []
    });
    fulcrum.set(state_b.clone());
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "open x" }),
        &mut log,
    );
    let (s1, ctx1) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 1");
    assert!(ctx1.as_deref().unwrap().contains("Desktop context delta"));
    assert!(ctx1.as_deref().unwrap().contains("win-x"));

    // Before Steer 1 is acknowledged, win-x closes and win-y opens (State C, no win-x).
    // Steer 2 MUST send a fresh lean baseline (listing win-y and omitting win-x) so
    // accepting both Steer 1 and Steer 2 leaves the harness knowing win-x is closed.
    let state_c = json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x4",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x2", "app_id": "com.crowbaros.Files", "title": "Home", "workspace": 2 },
            { "id": "0x4", "app_id": "com.crowbaros.Calc", "title": "win-y", "workspace": 1 }
        ],
        "displays": []
    });
    fulcrum.set(state_c);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "close x open y" }),
        &mut log,
    );
    let (s2, ctx2) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 2");
    let ctx2 = ctx2.expect("overlapping steer 2 must send fresh baseline");
    assert!(!ctx2.contains("Desktop context delta"), "must be baseline: {ctx2}");
    assert!(ctx2.contains("win-y"), "{ctx2}");
    assert!(!ctx2.contains("win-x"), "baseline must reflect win-x closed: {ctx2}");

    // Both accepted in dispatch order.
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: s1,
        taken: Ok(()),
    });
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: s2,
        taken: Ok(()),
    });
    svc.on_harness_readable(&mut log);

    // Case 2: pure revert (win-x opens in Steer 3, then closes back to confirmed State C in Steer 4).
    // Steer 4 must NOT be omitted; it must send a fresh lean baseline without win-x.
    fulcrum.set(state_b);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "reopen x" }),
        &mut log,
    );
    let (s3, _) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 3");

    fulcrum.set(json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x4",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "shell", "workspace": 1 },
            { "id": "0x2", "app_id": "com.crowbaros.Files", "title": "Home", "workspace": 2 },
            { "id": "0x4", "app_id": "com.crowbaros.Calc", "title": "win-y", "workspace": 1 }
        ],
        "displays": []
    }));
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "revert to c" }),
        &mut log,
    );
    let (s4, ctx4) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, context, .. } => Some((steer, context)),
            _ => None,
        })
        .expect("steer 4");
    let ctx4 = ctx4.expect("reverted overlapping steer must send fresh baseline, not omit");
    assert!(!ctx4.contains("Desktop context delta"), "must be baseline: {ctx4}");
    assert!(!ctx4.contains("win-x"), "baseline must reflect win-x closed: {ctx4}");

    handle.push_event(HarnessEvent::SteerAnswered {
        steer: s3,
        taken: Ok(()),
    });
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: s4,
        taken: Ok(()),
    });
    svc.on_harness_readable(&mut log);
}

struct ShareFulcrumState {
    snapshot: serde_json::Value,
    clipboard: serde_json::Value,
    selection: serde_json::Value,
    window_captures: std::collections::HashMap<String, serde_json::Value>,
    display_captures: std::collections::HashMap<String, serde_json::Value>,
    /// Optional explicit BGRA8888 raw pixel buffers for Wayland capture frames.
    window_pixels: std::collections::HashMap<String, Vec<u8>>,
    display_pixels: std::collections::HashMap<String, Vec<u8>>,
    /// Monotonic damage counter per `(kind, target)` bumped when `input_*` replies `drawn: true`.
    damage_generation: std::collections::HashMap<(String, String), u64>,
    locked: bool,
    /// Map of thread_id -> ("once" | "allowance") for clipboard/selection access.
    grants: std::collections::HashMap<String, String>,
    /// Map of (thread_id, kind, target) -> ("once" | "allowance") for window/display access.
    visual_grants: std::collections::HashMap<(String, String, String), String>,
    /// Map of (thread_id, window_id) -> ("once" | "allowance") for window use access.
    use_grants: std::collections::HashMap<(String, String), String>,
    /// Map of window_id -> thread_id for windows a thread's program opened, which
    /// that thread sees and uses with no share, locked or not (ADR 0046, #533).
    owned: std::collections::HashMap<String, String>,
    /// Optional forced error `(code, message)` returned on the next `input_*` op.
    forced_input_error: Option<(String, String)>,
    revoked_threads: Vec<String>,
    ended_turns: Vec<String>,
    read_calls: Vec<(String, String)>,
    input_requests: Vec<serde_json::Value>,
    /// When set, only this Fulcrum thread key holds Agent clipboard and selection state.
    agent_clipboard_thread: Option<String>,
    /// When true, transitions `locked` to true right after sending clipboard pipe fds.
    lock_on_clipboard_read: bool,
    /// When true, drops the manager connection on the next `crowbar_agent_context_v1.refresh`.
    drop_on_next_refresh: bool,
    /// When true, drops the manager connection on the next refresh WITHOUT removing the socket file so Lever can reconnect.
    drop_keep_socket_on_next_refresh: bool,
    /// When true, granted `crowbar_agent_ops_v1.wait` requests remain unanswered until cancelled.
    stall_granted_wait: bool,
    /// `(manager_conn_seq, obj_id, thread_id)` for every `CreateThreadSocket`.
    created_thread_sockets: Vec<(usize, u32, String)>,
    /// `(manager_conn_seq, obj_id)` for every explicit `crowbar_thread_socket_v1.destroy`.
    destroyed_thread_sockets: Vec<(usize, u32)>,
    /// Trees (#530): the bridge's object on the manager connection (0 when
    /// unbound), the windows whose `watch` waits to be sent, each window's
    /// tree as the bridge gave it (or why it gave none), the changes it is
    /// making, and how many reads the thread sockets took.
    tree_bridge: u32,
    tree_watch_queue: Vec<String>,
    trees: std::collections::HashMap<String, Result<(Vec<FakeTreeNode>, u32), String>>,
    tree_staged: std::collections::HashMap<u32, (String, Vec<FakeTreeNode>, Vec<u32>)>,
    tree_reads: usize,
    /// When true, every tree commit is refused; each is counted.
    refuse_tree_commits: bool,
    tree_commits: usize,
}

#[derive(Clone, Debug)]
struct FakeTreeNode {
    id: u32,
    parent: u32,
    index: u32,
    role: String,
    name: String,
    value: String,
    states: u32,
    actions: u32,
    rect: (i32, i32, i32, i32),
}

/// Sends a tree reader the tree Fulcrum holds, or why there is none.
fn send_fake_tree(conn: &mut fulcrum_wire::Connection, object: u32, tree: Result<(Vec<FakeTreeNode>, u32), String>) {
    use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1;
    match tree {
        Ok((nodes, focus)) => {
            for n in nodes {
                fake_wl_send(
                    conn,
                    object,
                    crowbar_agent_tree_v1::Event::Node {
                        id: n.id,
                        parent: n.parent,
                        index: n.index,
                        role: n.role,
                        name: n.name,
                        value: n.value,
                        states: n.states,
                        actions: n.actions,
                        x: n.rect.0,
                        y: n.rect.1,
                        width: n.rect.2,
                        height: n.rect.3,
                    },
                );
            }
            fake_wl_send(conn, object, crowbar_agent_tree_v1::Event::Done { focus });
        }
        Err(message) => fake_wl_send(
            conn,
            object,
            crowbar_agent_tree_v1::Event::Refused {
                reason: crowbar_agent_tree_v1::reason::UNAVAILABLE,
                message,
            },
        ),
    }
}

/// As `fake_wl_next`, calling `idle` while no message has come.
fn fake_wl_next_idle(
    conn: &mut fulcrum_wire::Connection,
    stop: &std::sync::atomic::AtomicBool,
    idle: &mut dyn FnMut(&mut fulcrum_wire::Connection),
) -> Option<fulcrum_wire::Incoming> {
    use std::os::fd::AsRawFd;
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        if let Ok(Some(msg)) = conn.next_message() {
            return Some(msg);
        }
        match conn.fill() {
            Ok(0) => {
                idle(conn);
                let mut pfd = [libc::pollfd {
                    fd: conn.stream().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                }];
                let _ = crowbar_lever::sys::poll(&mut pfd, 5);
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

impl ShareFulcrumState {
    fn owns(&self, thread: &str, window: &str) -> bool {
        self.owned.get(window).is_some_and(|owner| owner == thread)
    }
}

struct FakeShareFulcrum {
    sock: PathBuf,
    state: std::sync::Arc<std::sync::Mutex<ShareFulcrumState>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    wl_thread: Option<std::thread::JoinHandle<()>>,
}

fn fake_wl_send(conn: &mut fulcrum_wire::Connection, object: u32, msg: impl fulcrum_wire::Encode) {
    let mut writer = fulcrum_wire::ArgWriter::default();
    let opcode = msg.opcode();
    msg.encode(&mut writer);
    let (bytes, fds) = writer.finish(object, opcode).unwrap();
    if conn.queue(bytes, fds).is_err() {
        return;
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while let Ok(false) = conn.flush() {
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn fake_wl_next(
    conn: &mut fulcrum_wire::Connection,
    stop: &std::sync::atomic::AtomicBool,
) -> Option<fulcrum_wire::Incoming> {
    use std::os::fd::AsRawFd;
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        if let Ok(Some(msg)) = conn.next_message() {
            return Some(msg);
        }
        match conn.fill() {
            Ok(0) => {
                let mut pfd = [libc::pollfd {
                    fd: conn.stream().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                }];
                let _ = crowbar_lever::sys::poll(&mut pfd, 5);
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn deterministic_bgra_pixels(w: u32, h: u32, seed: &str) -> Vec<u8> {
    let mut hval: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed.as_bytes() {
        hval ^= u64::from(*b);
        hval = hval.wrapping_mul(0x0100_0000_01b3);
    }
    let b = (hval & 0xff) as u8;
    let g = ((hval >> 8) & 0xff) as u8;
    let r = ((hval >> 16) & 0xff) as u8;
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px[0] = b;
        px[1] = g;
        px[2] = r;
        px[3] = 0xff;
    }
    if out.len() >= 8 {
        out[4] = ((hval >> 24) & 0xff) as u8;
        out[5] = ((hval >> 32) & 0xff) as u8;
        out[6] = ((hval >> 40) & 0xff) as u8;
    }
    out
}

fn serve_fake_share_thread_client(
    stream: std::os::unix::net::UnixStream,
    thread_id: &str,
    state: std::sync::Arc<std::sync::Mutex<ShareFulcrumState>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use fulcrum_wire::protocol::{
        crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_op_v1, crowbar_agent_ops_v1},
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::{
            ext_foreign_toplevel_image_capture_source_manager_v1, ext_output_image_capture_source_manager_v1,
        },
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        wayland::{wl_callback, wl_display, wl_output, wl_registry, wl_shm, wl_shm_pool},
    };
    use fulcrum_wire::{ArgReader, Connection, NewId};
    use std::collections::HashMap;
    use std::os::fd::OwnedFd;

    let Ok(mut conn) = Connection::new(stream) else {
        return;
    };
    let mut registry_id = 0u32;
    let mut shm_id = 0u32;
    let mut toplevel_src_mgr = 0u32;
    let mut output_src_mgr = 0u32;
    let mut cap_mgr = 0u32;
    let mut ops_id = 0u32;
    let mut output_globals: HashMap<u32, String> = HashMap::new(); // global_name -> display name
    let mut output_objs: HashMap<u32, String> = HashMap::new(); // obj_id -> display name
    let mut toplevel_handles: HashMap<u32, String> = HashMap::new(); // handle_id -> window id
    let mut sources: HashMap<u32, (String, String)> = HashMap::new(); // source_id -> (kind, target)
    struct FakeCaptureSession {
        kind: String,
        target: String,
        width: u32,
        height: u32,
        last_frame: Option<(u32, u32, u64, Vec<u8>)>,
    }

    let mut sessions: HashMap<u32, FakeCaptureSession> = HashMap::new();
    let mut frames: HashMap<u32, (u32, Option<u32>)> = HashMap::new(); // frame_id -> (session_id, buffer_id)
    let mut pools: HashMap<u32, OwnedFd> = HashMap::new();
    let mut buffers: HashMap<u32, u32> = HashMap::new();
    let mut next_server_id = 0xff00_0001u32;
    // Tree reads waiting on the bridge: (object, window).
    let pending_trees: std::rc::Rc<std::cell::RefCell<Vec<(u32, String)>>> = std::rc::Rc::default();
    let tree_state = std::sync::Arc::clone(&state);
    let waiting_trees = std::rc::Rc::clone(&pending_trees);
    let mut answer_trees = move |c: &mut Connection| {
        waiting_trees.borrow_mut().retain(|(obj, window)| {
            let tree = tree_state.lock().unwrap().trees.get(window).cloned();
            match tree {
                Some(tree) => {
                    send_fake_tree(c, *obj, tree);
                    false
                }
                None => true,
            }
        });
    };

    while let Some(msg) = fake_wl_next_idle(&mut conn, &stop, &mut answer_trees) {
        let mut reader = ArgReader::new(&msg.body, conn.fds());
        let obj = msg.header.object;
        if obj == 1 {
            if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                match req {
                    wl_display::Request::GetRegistry { registry } => {
                        registry_id = registry.0;
                        for (name, iface) in [
                            (1u32, wl_shm::NAME),
                            (2, ext_foreign_toplevel_list_v1::NAME),
                            (3, ext_output_image_capture_source_manager_v1::NAME),
                            (4, ext_foreign_toplevel_image_capture_source_manager_v1::NAME),
                            (5, ext_image_copy_capture_manager_v1::NAME),
                            (6, crowbar_agent_ops_v1::NAME),
                        ] {
                            fake_wl_send(
                                &mut conn,
                                registry_id,
                                wl_registry::Event::Global {
                                    name,
                                    interface: iface.into(),
                                    version: 1,
                                },
                            );
                        }
                        let mut next_g = 10u32;
                        let disp_names: Vec<String> = {
                            let g = state.lock().unwrap();
                            let mut names: Vec<String> = g.display_captures.keys().cloned().collect();
                            if let Some(arr) = g.snapshot["displays"].as_array() {
                                for d in arr {
                                    if let Some(n) = d["name"].as_str()
                                        && !names.iter().any(|x| x == n)
                                    {
                                        names.push(n.to_string());
                                    }
                                }
                            }
                            names
                        };
                        for dname in disp_names {
                            output_globals.insert(next_g, dname);
                            fake_wl_send(
                                &mut conn,
                                registry_id,
                                wl_registry::Event::Global {
                                    name: next_g,
                                    interface: wl_output::NAME.into(),
                                    version: 4,
                                },
                            );
                            next_g += 1;
                        }
                    }
                    wl_display::Request::Sync { callback } => {
                        fake_wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                    }
                }
            }
        } else if obj == registry_id {
            if let Ok(wl_registry::Request::Bind { name, id }) =
                wl_registry::Request::decode(msg.header.opcode, &mut reader)
            {
                match id.interface.as_str() {
                    wl_shm::NAME => shm_id = id.id,
                    wl_output::NAME => {
                        if let Some(dname) = output_globals.get(&name).cloned() {
                            output_objs.insert(id.id, dname.clone());
                            fake_wl_send(&mut conn, id.id, wl_output::Event::Name { name: dname });
                            fake_wl_send(&mut conn, id.id, wl_output::Event::Done);
                        }
                    }
                    ext_foreign_toplevel_list_v1::NAME => {
                        let list_id = id.id;
                        let listed: Vec<(String, String, String)> = {
                            let g = state.lock().unwrap();
                            {
                                g.window_captures
                                    .iter()
                                    .filter(|(wid, _)| g.owns(thread_id, wid) || !g.locked)
                                    .filter(|(wid, _)| {
                                        g.owns(thread_id, wid)
                                            || g.use_grants.contains_key(&(thread_id.to_string(), (*wid).clone()))
                                            || g.visual_grants.contains_key(&(
                                                thread_id.to_string(),
                                                "window".to_string(),
                                                (*wid).clone(),
                                            ))
                                    })
                                    .map(|(wid, val)| {
                                        (
                                            wid.clone(),
                                            val["title"].as_str().unwrap_or("").to_string(),
                                            val["app_id"].as_str().unwrap_or("").to_string(),
                                        )
                                    })
                                    .collect()
                            }
                        };
                        for (wid, title, app_id) in listed {
                            let hid = next_server_id;
                            next_server_id += 1;
                            toplevel_handles.insert(hid, wid.clone());
                            fake_wl_send(
                                &mut conn,
                                list_id,
                                ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel: NewId(hid) },
                            );
                            fake_wl_send(
                                &mut conn,
                                hid,
                                ext_foreign_toplevel_handle_v1::Event::Identifier { identifier: wid },
                            );
                            fake_wl_send(&mut conn, hid, ext_foreign_toplevel_handle_v1::Event::Title { title });
                            fake_wl_send(&mut conn, hid, ext_foreign_toplevel_handle_v1::Event::AppId { app_id });
                            fake_wl_send(&mut conn, hid, ext_foreign_toplevel_handle_v1::Event::Done);
                        }
                    }
                    ext_output_image_capture_source_manager_v1::NAME => output_src_mgr = id.id,
                    ext_foreign_toplevel_image_capture_source_manager_v1::NAME => toplevel_src_mgr = id.id,
                    ext_image_copy_capture_manager_v1::NAME => cap_mgr = id.id,
                    crowbar_agent_ops_v1::NAME => ops_id = id.id,
                    _ => {}
                }
            }
        } else if obj == shm_id {
            if let Ok(wl_shm::Request::CreatePool { id, fd, .. }) =
                wl_shm::Request::decode(msg.header.opcode, &mut reader)
            {
                pools.insert(id.0, fd);
            }
        } else if pools.contains_key(&obj) {
            if let Ok(wl_shm_pool::Request::CreateBuffer { id, .. }) =
                wl_shm_pool::Request::decode(msg.header.opcode, &mut reader)
            {
                buffers.insert(id.0, obj);
            }
        } else if obj == toplevel_src_mgr {
            if let Ok(ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
                source,
                toplevel_handle,
            }) =
                ext_foreign_toplevel_image_capture_source_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                && let Some(wid) = toplevel_handles.get(&toplevel_handle.0).cloned()
            {
                sources.insert(source.0, ("window".to_string(), wid));
            }
        } else if obj == output_src_mgr {
            if let Ok(ext_output_image_capture_source_manager_v1::Request::CreateSource { source, output }) =
                ext_output_image_capture_source_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                && let Some(dname) = output_objs.get(&output.0).cloned()
            {
                sources.insert(source.0, ("display".to_string(), dname));
            }
        } else if obj == cap_mgr {
            if let Ok(ext_image_copy_capture_manager_v1::Request::CreateSession { session, source, .. }) =
                ext_image_copy_capture_manager_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                let Some((kind, target)) = sources.get(&source.0).cloned() else {
                    fake_wl_send(&mut conn, session.0, ext_image_copy_capture_session_v1::Event::Stopped);
                    continue;
                };
                let dims = {
                    let g = state.lock().unwrap();
                    let owned = kind == "window" && g.owns(thread_id, &target);
                    let allowed = owned
                        || !g.locked
                            && ((kind == "window"
                                && g.use_grants.contains_key(&(thread_id.to_string(), target.clone())))
                                || g.visual_grants.contains_key(&(
                                    thread_id.to_string(),
                                    kind.clone(),
                                    target.clone(),
                                )));
                    if !allowed {
                        None
                    } else {
                        let meta = if kind == "window" {
                            g.window_captures.get(&target)
                        } else {
                            g.display_captures.get(&target)
                        };
                        meta.map(|v| {
                            (
                                v["width"].as_u64().unwrap_or(64) as u32,
                                v["height"].as_u64().unwrap_or(48) as u32,
                            )
                        })
                    }
                };
                if let Some((w, h)) = dims {
                    sessions.insert(
                        session.0,
                        FakeCaptureSession {
                            kind,
                            target,
                            width: w,
                            height: h,
                            last_frame: None,
                        },
                    );
                    fake_wl_send(
                        &mut conn,
                        session.0,
                        ext_image_copy_capture_session_v1::Event::BufferSize { width: w, height: h },
                    );
                    fake_wl_send(
                        &mut conn,
                        session.0,
                        ext_image_copy_capture_session_v1::Event::ShmFormat {
                            format: wl_shm::format::ARGB8888,
                        },
                    );
                    fake_wl_send(&mut conn, session.0, ext_image_copy_capture_session_v1::Event::Done);
                } else {
                    fake_wl_send(&mut conn, session.0, ext_image_copy_capture_session_v1::Event::Stopped);
                }
            }
        } else if sessions.contains_key(&obj) {
            if let Ok(req) = ext_image_copy_capture_session_v1::Request::decode(msg.header.opcode, &mut reader) {
                match req {
                    ext_image_copy_capture_session_v1::Request::CreateFrame { frame } => {
                        frames.insert(frame.0, (obj, None));
                    }
                    ext_image_copy_capture_session_v1::Request::Destroy => {
                        sessions.remove(&obj);
                    }
                }
            }
        } else if let Some((sess_id, attached)) = frames.get_mut(&obj) {
            let sess_id = *sess_id;
            if let Ok(req) = ext_image_copy_capture_frame_v1::Request::decode(msg.header.opcode, &mut reader) {
                match req {
                    ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => {
                        *attached = Some(buffer.0);
                    }
                    ext_image_copy_capture_frame_v1::Request::Capture => {
                        let Some(buf_id) = *attached else {
                            fake_wl_send(
                                &mut conn,
                                obj,
                                ext_image_copy_capture_frame_v1::Event::Failed {
                                    reason: ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                                },
                            );
                            continue;
                        };
                        let Some((kind, target, sess_w, sess_h)) = sessions
                            .get(&sess_id)
                            .map(|s| (s.kind.clone(), s.target.clone(), s.width, s.height))
                        else {
                            fake_wl_send(
                                &mut conn,
                                obj,
                                ext_image_copy_capture_frame_v1::Event::Failed {
                                    reason: ext_image_copy_capture_frame_v1::failure_reason::STOPPED,
                                },
                            );
                            continue;
                        };
                        let live = {
                            let mut g = state.lock().unwrap();
                            let op_name = if kind == "window" {
                                "capture_window"
                            } else {
                                "capture_display"
                            };
                            g.read_calls
                                .push((op_name.to_string(), format!("{thread_id}:{target}")));
                            let owned = kind == "window" && g.owns(thread_id, &target);
                            if g.locked && !owned {
                                None
                            } else {
                                let has_use = owned
                                    || kind == "window"
                                        && g.use_grants.contains_key(&(thread_id.to_string(), target.clone()));
                                let key = (thread_id.to_string(), kind.clone(), target.clone());
                                let granted = if has_use {
                                    true
                                } else if let Some(scope) = g.visual_grants.get(&key).cloned() {
                                    if scope == "once" {
                                        g.visual_grants.remove(&key);
                                    }
                                    true
                                } else {
                                    false
                                };
                                if !granted {
                                    None
                                } else if kind == "window" {
                                    let meta = g.window_captures.get(&target);
                                    let lw = meta
                                        .and_then(|v| v["width"].as_u64())
                                        .map(|n| n as u32)
                                        .unwrap_or(sess_w);
                                    let lh = meta
                                        .and_then(|v| v["height"].as_u64())
                                        .map(|n| n as u32)
                                        .unwrap_or(sess_h);
                                    let damage_gen = g
                                        .damage_generation
                                        .get(&(kind.clone(), target.clone()))
                                        .copied()
                                        .unwrap_or(0);
                                    let px = if let Some(raw) = g.window_pixels.get(&target) {
                                        raw.clone()
                                    } else {
                                        let seed = meta.and_then(|v| v["data_base64"].as_str()).unwrap_or(&target);
                                        deterministic_bgra_pixels(lw, lh, seed)
                                    };
                                    Some((lw, lh, damage_gen, px))
                                } else {
                                    let meta = g.display_captures.get(&target);
                                    let lw = meta
                                        .and_then(|v| v["width"].as_u64())
                                        .map(|n| n as u32)
                                        .unwrap_or(sess_w);
                                    let lh = meta
                                        .and_then(|v| v["height"].as_u64())
                                        .map(|n| n as u32)
                                        .unwrap_or(sess_h);
                                    let damage_gen = g
                                        .damage_generation
                                        .get(&(kind.clone(), target.clone()))
                                        .copied()
                                        .unwrap_or(0);
                                    let px = if let Some(raw) = g.display_pixels.get(&target) {
                                        raw.clone()
                                    } else {
                                        let seed = meta.and_then(|v| v["data_base64"].as_str()).unwrap_or(&target);
                                        deterministic_bgra_pixels(lw, lh, seed)
                                    };
                                    Some((lw, lh, damage_gen, px))
                                }
                            }
                        };
                        if let Some((lw, lh, damage_gen, pixels)) = live {
                            if (lw, lh) != (sess_w, sess_h) {
                                if let Some(sess) = sessions.get_mut(&sess_id) {
                                    sess.width = lw;
                                    sess.height = lh;
                                }
                                fake_wl_send(
                                    &mut conn,
                                    sess_id,
                                    ext_image_copy_capture_session_v1::Event::BufferSize { width: lw, height: lh },
                                );
                                fake_wl_send(&mut conn, sess_id, ext_image_copy_capture_session_v1::Event::Done);
                                fake_wl_send(
                                    &mut conn,
                                    obj,
                                    ext_image_copy_capture_frame_v1::Event::Failed {
                                        reason: ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                                    },
                                );
                                continue;
                            }
                            let unchanged = sessions
                                .get(&sess_id)
                                .is_some_and(|s| s.last_frame.as_ref() == Some(&(lw, lh, damage_gen, pixels.clone())));
                            if unchanged {
                                // Park unchanged frame so Lever's trailing wl_display.sync arrives first.
                                continue;
                            }
                            if let Some(sess) = sessions.get_mut(&sess_id) {
                                sess.last_frame = Some((lw, lh, damage_gen, pixels.clone()));
                            }
                            let pool = buffers[&buf_id];
                            let fd = &pools[&pool];
                            let _ = rustix::io::pwrite(fd, &pixels, 0);
                            fake_wl_send(&mut conn, obj, ext_image_copy_capture_frame_v1::Event::Ready);
                        } else {
                            fake_wl_send(&mut conn, sess_id, ext_image_copy_capture_session_v1::Event::Stopped);
                            fake_wl_send(
                                &mut conn,
                                obj,
                                ext_image_copy_capture_frame_v1::Event::Failed {
                                    reason: ext_image_copy_capture_frame_v1::failure_reason::STOPPED,
                                },
                            );
                        }
                    }
                    ext_image_copy_capture_frame_v1::Request::Destroy => {
                        frames.remove(&obj);
                    }
                    _ => {}
                }
            }
        } else if obj == ops_id
            && let Ok(req) = crowbar_agent_ops_v1::Request::decode(msg.header.opcode, &mut reader)
        {
            let btn_str = |b: u32| match b {
                crowbar_agent_ops_v1::button::RIGHT => "right",
                crowbar_agent_ops_v1::button::MIDDLE => "middle",
                _ => "left",
            };
            let map_err_reason = |code: &str| match code {
                "not_shared" => crowbar_agent_op_v1::reason::NOT_SHARED,
                "stepped_in" => crowbar_agent_op_v1::reason::STEPPED_IN,
                "in_use" => crowbar_agent_op_v1::reason::IN_USE,
                "locked" => crowbar_agent_op_v1::reason::LOCKED,
                "stopped" => crowbar_agent_op_v1::reason::STOPPED,
                "not_found" => crowbar_agent_op_v1::reason::NOT_FOUND,
                "not_visible" => crowbar_agent_op_v1::reason::NOT_VISIBLE,
                "invalid_request" => crowbar_agent_op_v1::reason::INVALID_REQUEST,
                "busy" => crowbar_agent_op_v1::reason::BUSY,
                _ => crowbar_agent_op_v1::reason::UNAVAILABLE,
            };
            match req {
                crowbar_agent_ops_v1::Request::Click {
                    id,
                    window_id,
                    x,
                    y,
                    button,
                    count,
                    wait_ms,
                } => {
                    let rec = json!({
                        "op": "input_click",
                        "thread": thread_id,
                        "id": window_id,
                        "x": x,
                        "y": y,
                        "button": btn_str(button),
                        "count": count,
                        "wait_ms": wait_ms,
                    });
                    let outcome = {
                        let mut g = state.lock().unwrap();
                        g.input_requests.push(rec);
                        if g.locked && !g.owns(thread_id, &window_id) {
                            Err((crowbar_agent_op_v1::reason::LOCKED, "the desktop is locked".to_string()))
                        } else if let Some((code, msg)) = g.forced_input_error.take() {
                            Err((map_err_reason(&code), msg))
                        } else if g.owns(thread_id, &window_id)
                            || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()))
                        {
                            *g.damage_generation
                                .entry(("window".to_string(), window_id))
                                .or_insert(0) += 1;
                            Ok(1u32)
                        } else {
                            Err((
                                crowbar_agent_op_v1::reason::NOT_SHARED,
                                "window is not shared for use with this thread".to_string(),
                            ))
                        }
                    };
                    match outcome {
                        Ok(drawn) => fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn }),
                        Err((reason, message)) => {
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message })
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::Drag {
                    id,
                    window_id,
                    from_x,
                    from_y,
                    to_x,
                    to_y,
                    button,
                    wait_ms,
                } => {
                    let rec = json!({
                        "op": "input_drag",
                        "thread": thread_id,
                        "id": window_id,
                        "from_x": from_x,
                        "from_y": from_y,
                        "to_x": to_x,
                        "to_y": to_y,
                        "button": btn_str(button),
                        "wait_ms": wait_ms,
                    });
                    let outcome = {
                        let mut g = state.lock().unwrap();
                        g.input_requests.push(rec);
                        if g.locked && !g.owns(thread_id, &window_id) {
                            Err((crowbar_agent_op_v1::reason::LOCKED, "the desktop is locked".to_string()))
                        } else if let Some((code, msg)) = g.forced_input_error.take() {
                            Err((map_err_reason(&code), msg))
                        } else if g.owns(thread_id, &window_id)
                            || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()))
                        {
                            *g.damage_generation
                                .entry(("window".to_string(), window_id))
                                .or_insert(0) += 1;
                            Ok(1u32)
                        } else {
                            Err((
                                crowbar_agent_op_v1::reason::NOT_SHARED,
                                "window is not shared for use with this thread".to_string(),
                            ))
                        }
                    };
                    match outcome {
                        Ok(drawn) => fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn }),
                        Err((reason, message)) => {
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message })
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::Scroll {
                    id,
                    window_id,
                    x,
                    y,
                    dx,
                    dy,
                    wait_ms,
                } => {
                    let rec = json!({
                        "op": "input_scroll",
                        "thread": thread_id,
                        "id": window_id,
                        "x": x,
                        "y": y,
                        "dx": dx,
                        "dy": dy,
                        "wait_ms": wait_ms,
                    });
                    let outcome = {
                        let mut g = state.lock().unwrap();
                        g.input_requests.push(rec);
                        if g.locked && !g.owns(thread_id, &window_id) {
                            Err((crowbar_agent_op_v1::reason::LOCKED, "the desktop is locked".to_string()))
                        } else if let Some((code, msg)) = g.forced_input_error.take() {
                            Err((map_err_reason(&code), msg))
                        } else if g.owns(thread_id, &window_id)
                            || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()))
                        {
                            *g.damage_generation
                                .entry(("window".to_string(), window_id))
                                .or_insert(0) += 1;
                            Ok(1u32)
                        } else {
                            Err((
                                crowbar_agent_op_v1::reason::NOT_SHARED,
                                "window is not shared for use with this thread".to_string(),
                            ))
                        }
                    };
                    match outcome {
                        Ok(drawn) => fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn }),
                        Err((reason, message)) => {
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message })
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::Key {
                    id,
                    window_id,
                    key,
                    wait_ms,
                } => {
                    let rec = json!({
                        "op": "input_key",
                        "thread": thread_id,
                        "id": window_id,
                        "key": key,
                        "wait_ms": wait_ms,
                    });
                    let outcome = {
                        let mut g = state.lock().unwrap();
                        g.input_requests.push(rec);
                        if g.locked && !g.owns(thread_id, &window_id) {
                            Err((crowbar_agent_op_v1::reason::LOCKED, "the desktop is locked".to_string()))
                        } else if let Some((code, msg)) = g.forced_input_error.take() {
                            Err((map_err_reason(&code), msg))
                        } else if g.owns(thread_id, &window_id)
                            || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()))
                        {
                            *g.damage_generation
                                .entry(("window".to_string(), window_id))
                                .or_insert(0) += 1;
                            Ok(1u32)
                        } else {
                            Err((
                                crowbar_agent_op_v1::reason::NOT_SHARED,
                                "window is not shared for use with this thread".to_string(),
                            ))
                        }
                    };
                    match outcome {
                        Ok(drawn) => fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn }),
                        Err((reason, message)) => {
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message })
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::Text {
                    id,
                    window_id,
                    text,
                    wait_ms,
                } => {
                    let rec = json!({
                        "op": "input_text",
                        "thread": thread_id,
                        "id": window_id,
                        "text": text,
                        "wait_ms": wait_ms,
                    });
                    let outcome = {
                        let mut g = state.lock().unwrap();
                        g.input_requests.push(rec);
                        if g.locked && !g.owns(thread_id, &window_id) {
                            Err((crowbar_agent_op_v1::reason::LOCKED, "the desktop is locked".to_string()))
                        } else if let Some((code, msg)) = g.forced_input_error.take() {
                            Err((map_err_reason(&code), msg))
                        } else if g.owns(thread_id, &window_id)
                            || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()))
                        {
                            *g.damage_generation
                                .entry(("window".to_string(), window_id))
                                .or_insert(0) += 1;
                            Ok(1u32)
                        } else {
                            Err((
                                crowbar_agent_op_v1::reason::NOT_SHARED,
                                "window is not shared for use with this thread".to_string(),
                            ))
                        }
                    };
                    match outcome {
                        Ok(drawn) => fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn }),
                        Err((reason, message)) => {
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message })
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::Wait { id, window_id, wait_ms } => {
                    let rec = json!({
                        "op": "input_wait",
                        "thread": thread_id,
                        "id": window_id,
                        "wait_ms": wait_ms,
                    });
                    let outcome = {
                        let mut g = state.lock().unwrap();
                        g.input_requests.push(rec);
                        if g.locked && !g.owns(thread_id, &window_id) {
                            Err((crowbar_agent_op_v1::reason::LOCKED, "the desktop is locked".to_string()))
                        } else if let Some((code, msg)) = g.forced_input_error.take() {
                            Err((map_err_reason(&code), msg))
                        } else if g.owns(thread_id, &window_id)
                            || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()))
                        {
                            if g.stall_granted_wait {
                                Ok(None)
                            } else {
                                *g.damage_generation
                                    .entry(("window".to_string(), window_id))
                                    .or_insert(0) += 1;
                                Ok(Some(1u32))
                            }
                        } else {
                            Err((
                                crowbar_agent_op_v1::reason::NOT_SHARED,
                                "window is not shared for use with this thread".to_string(),
                            ))
                        }
                    };
                    match outcome {
                        Ok(Some(drawn)) => fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn }),
                        Ok(None) => {}
                        Err((reason, message)) => {
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message })
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::ReadTree { id, window_id } => {
                    use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1;
                    let (locked, seen, tree) = {
                        let mut g = state.lock().unwrap();
                        g.tree_reads += 1;
                        let seen = g.visual_grants.contains_key(&(
                            thread_id.to_string(),
                            "window".to_string(),
                            window_id.clone(),
                        )) || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()));
                        (g.locked, seen, g.trees.get(&window_id).cloned())
                    };
                    if locked {
                        fake_wl_send(
                            &mut conn,
                            id.0,
                            crowbar_agent_tree_v1::Event::Refused {
                                reason: crowbar_agent_tree_v1::reason::LOCKED,
                                message: "the desktop is locked".into(),
                            },
                        );
                    } else if !seen {
                        fake_wl_send(
                            &mut conn,
                            id.0,
                            crowbar_agent_tree_v1::Event::Refused {
                                reason: crowbar_agent_tree_v1::reason::NOT_SHARED,
                                message: "no share lets this thread see the window".into(),
                            },
                        );
                    } else if let Some(tree) = tree {
                        send_fake_tree(&mut conn, id.0, tree);
                    } else {
                        state.lock().unwrap().tree_watch_queue.push(window_id.clone());
                        pending_trees.borrow_mut().push((id.0, window_id));
                    }
                }
                crowbar_agent_ops_v1::Request::ReadClipboard { id, kind, source, .. } => {
                    let is_agent = source == crowbar_agent_ops_v1::clipboard_source::AGENT;
                    let is_sel_only = kind == crowbar_agent_ops_v1::clipboard_kind::PRIMARY_SELECTION;
                    let include_sel = kind == crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD_AND_SELECTION;
                    let op_name = if is_sel_only {
                        "read_selection"
                    } else {
                        "read_clipboard"
                    };
                    let payload = {
                        let mut g = state.lock().unwrap();
                        g.read_calls.push((
                            if is_agent {
                                format!("{op_name}:agent")
                            } else {
                                op_name.to_string()
                            },
                            thread_id.to_string(),
                        ));
                        if g.locked {
                            Err((
                                crowbar_agent_clipboard_read_v1::reason::LOCKED,
                                "Desktop is locked.".to_string(),
                            ))
                        } else if is_agent {
                            let holds = g.agent_clipboard_thread.as_ref().is_none_or(|t| t == thread_id);
                            if holds {
                                Ok((
                                    (!is_sel_only).then(|| g.clipboard.clone()),
                                    (is_sel_only || include_sel).then(|| g.selection.clone()),
                                ))
                            } else {
                                Ok((
                                    (!is_sel_only).then(|| json!({ "empty": true })),
                                    (is_sel_only || include_sel).then(|| json!({ "empty": true })),
                                ))
                            }
                        } else if let Some(scope) = g.grants.get(thread_id).cloned() {
                            if scope == "once" {
                                g.grants.remove(thread_id);
                            }
                            if g.lock_on_clipboard_read {
                                g.locked = true;
                                g.snapshot["locked"] = json!(true);
                            }
                            Ok((
                                (!is_sel_only).then(|| g.clipboard.clone()),
                                (is_sel_only || include_sel).then(|| g.selection.clone()),
                            ))
                        } else {
                            Err((
                                crowbar_agent_clipboard_read_v1::reason::NOT_SHARED,
                                "Clipboard is not shared with this thread.".to_string(),
                            ))
                        }
                    };
                    let write_pipe = |bytes: Vec<u8>| -> OwnedFd {
                        let (rfd, wfd) = rustix::pipe::pipe().expect("pipe");
                        std::thread::spawn(move || {
                            use std::io::Write;
                            let mut f = std::fs::File::from(wfd);
                            let _ = f.write_all(&bytes);
                        });
                        rfd
                    };
                    match payload {
                        Err((reason, message)) => {
                            fake_wl_send(
                                &mut conn,
                                id.0,
                                crowbar_agent_clipboard_read_v1::Event::Refused { reason, message },
                            );
                        }
                        Ok((clip_val, sel_val)) => {
                            if let Some(clip) = clip_val {
                                if clip["empty"].as_bool().unwrap_or(true) {
                                    fake_wl_send(
                                        &mut conn,
                                        id.0,
                                        crowbar_agent_clipboard_read_v1::Event::ClipboardEmpty,
                                    );
                                } else if let Some(b64) = clip["data_base64"].as_str() {
                                    let raw = decode_b64_test(b64);
                                    let mime = clip["mime"].as_str().unwrap_or("image/png").to_string();
                                    let rfd = write_pipe(raw);
                                    fake_wl_send(
                                        &mut conn,
                                        id.0,
                                        crowbar_agent_clipboard_read_v1::Event::Clipboard {
                                            mime_type: mime,
                                            fd: rfd,
                                        },
                                    );
                                } else {
                                    let text = clip["text"].as_str().unwrap_or("").as_bytes().to_vec();
                                    let mime = clip["mime"].as_str().unwrap_or("text/plain;charset=utf-8").to_string();
                                    let rfd = write_pipe(text);
                                    fake_wl_send(
                                        &mut conn,
                                        id.0,
                                        crowbar_agent_clipboard_read_v1::Event::Clipboard {
                                            mime_type: mime,
                                            fd: rfd,
                                        },
                                    );
                                }
                            }
                            if let Some(sel) = sel_val {
                                if sel["empty"].as_bool().unwrap_or(true) {
                                    fake_wl_send(
                                        &mut conn,
                                        id.0,
                                        crowbar_agent_clipboard_read_v1::Event::SelectionEmpty,
                                    );
                                } else {
                                    let text = sel["text"].as_str().unwrap_or("").as_bytes().to_vec();
                                    let mime = sel["mime"].as_str().unwrap_or("text/plain").to_string();
                                    let rfd = write_pipe(text);
                                    fake_wl_send(
                                        &mut conn,
                                        id.0,
                                        crowbar_agent_clipboard_read_v1::Event::Selection {
                                            mime_type: mime,
                                            fd: rfd,
                                        },
                                    );
                                }
                            }
                            fake_wl_send(&mut conn, id.0, crowbar_agent_clipboard_read_v1::Event::Done);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn decode_b64_test(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => continue,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

impl FakeShareFulcrum {
    fn start(dir: &std::path::Path) -> Self {
        use fulcrum_wire::protocol::crowbar_agent_v1::{
            crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_thread_socket_v1,
        };
        use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
        use fulcrum_wire::{ArgReader, Connection};
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        let wl_sock = dir.join("fulcrum-wl");
        let _ = std::fs::remove_file(&wl_sock);
        let wl_listener = UnixListener::bind(&wl_sock).expect("bind fake share fulcrum wayland socket");
        wl_listener.set_nonblocking(true).expect("nonblocking");
        let threads_dir = dir.join("threads");
        std::fs::create_dir_all(&threads_dir).expect("create fake threads dir");

        let state = Arc::new(Mutex::new(ShareFulcrumState {
            snapshot: enriched_snapshot_a(),
            clipboard: json!({
                "reply": "clipboard",
                "empty": false,
                "mime": "text/plain;charset=utf-8",
                "text": "hello from clipboard",
                "bytes": 20,
                "truncated": false
            }),
            selection: json!({
                "reply": "selection",
                "empty": false,
                "mime": "text/plain",
                "text": "selected text",
                "bytes": 13,
                "truncated": false
            }),
            window_captures: std::collections::HashMap::new(),
            display_captures: std::collections::HashMap::new(),
            window_pixels: std::collections::HashMap::new(),
            display_pixels: std::collections::HashMap::new(),
            damage_generation: std::collections::HashMap::new(),
            locked: false,
            grants: std::collections::HashMap::new(),
            visual_grants: std::collections::HashMap::new(),
            use_grants: std::collections::HashMap::new(),
            owned: std::collections::HashMap::new(),
            forced_input_error: None,
            revoked_threads: Vec::new(),
            ended_turns: Vec::new(),
            read_calls: Vec::new(),
            input_requests: Vec::new(),
            agent_clipboard_thread: None,
            lock_on_clipboard_read: false,
            drop_on_next_refresh: false,
            drop_keep_socket_on_next_refresh: false,
            stall_granted_wait: false,
            created_thread_sockets: Vec::new(),
            destroyed_thread_sockets: Vec::new(),
            tree_bridge: 0,
            tree_watch_queue: Vec::new(),
            trees: std::collections::HashMap::new(),
            tree_staged: std::collections::HashMap::new(),
            tree_reads: 0,
            refuse_tree_commits: false,
            tree_commits: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let st_wl = Arc::clone(&state);
        let stop_wl = Arc::clone(&stop);
        let wl_sock_path = wl_sock.clone();
        let wl_thread = std::thread::spawn(move || {
            let mut next_sock = 0u32;
            let mut conn_seq = 0usize;
            let mut active_listeners: std::collections::HashMap<
                u32,
                (PathBuf, Arc<AtomicBool>, std::thread::JoinHandle<()>),
            > = std::collections::HashMap::new();
            while !stop_wl.load(Ordering::Relaxed) {
                match wl_listener.accept() {
                    Ok((stream, _)) => {
                        let Ok(mut conn) = Connection::new(stream) else {
                            continue;
                        };
                        conn_seq += 1;
                        let mut registry_id = 0u32;
                        let mut manager_id = 0u32;
                        let mut context_id = 0u32;
                        let mut prev_displays = std::collections::HashSet::new();
                        let mut prev_windows = std::collections::HashSet::new();
                        let st_idle = Arc::clone(&st_wl);
                        let mut send_watches = |c: &mut Connection| {
                            use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_bridge_v1;
                            let (bridge, queue, snap) = {
                                let mut g = st_idle.lock().unwrap();
                                if g.tree_bridge == 0 {
                                    return;
                                }
                                (
                                    g.tree_bridge,
                                    std::mem::take(&mut g.tree_watch_queue),
                                    g.snapshot.clone(),
                                )
                            };
                            for window_id in queue {
                                let win = snap["windows"]
                                    .as_array()
                                    .and_then(|ws| ws.iter().find(|w| w["id"] == window_id.as_str()))
                                    .cloned()
                                    .unwrap_or(json!({}));
                                let width = win["rect"]["width"].as_i64().unwrap_or(0) as i32;
                                let height = win["rect"]["height"].as_i64().unwrap_or(0) as i32;
                                fake_wl_send(
                                    c,
                                    bridge,
                                    crowbar_agent_tree_bridge_v1::Event::Watch {
                                        // "Notes" is the tree tests' GTK app; every other window another process.
                                        pid: if window_id == "0x3" { 4242 } else { 5151 },
                                        window_id,
                                        title: win["title"].as_str().unwrap_or("").to_string(),
                                        alike: 1,
                                        x: 0,
                                        y: 0,
                                        width,
                                        height,
                                        surface_width: width,
                                        surface_height: height,
                                    },
                                );
                            }
                        };
                        while let Some(msg) = fake_wl_next_idle(&mut conn, &stop_wl, &mut send_watches) {
                            let mut reader = ArgReader::new(&msg.body, conn.fds());
                            let obj = msg.header.object;
                            if obj == 1 {
                                if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                                    match req {
                                        wl_display::Request::GetRegistry { registry } => {
                                            registry_id = registry.0;
                                            fake_wl_send(
                                                &mut conn,
                                                registry_id,
                                                wl_registry::Event::Global {
                                                    name: 1,
                                                    interface: crowbar_agent_manager_v1::NAME.into(),
                                                    version: 1,
                                                },
                                            );
                                            fake_wl_send(
                                                &mut conn,
                                                registry_id,
                                                wl_registry::Event::Global {
                                                    name: 2,
                                                    interface: crowbar_agent_context_v1::NAME.into(),
                                                    version: 1,
                                                },
                                            );
                                            fake_wl_send(
                                                &mut conn,
                                                registry_id,
                                                wl_registry::Event::Global {
                                                    name: 3,
                                                    interface: fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_bridge_v1::NAME.into(),
                                                    version: 1,
                                                },
                                            );
                                        }
                                        wl_display::Request::Sync { callback } => {
                                            fake_wl_send(
                                                &mut conn,
                                                callback.0,
                                                wl_callback::Event::Done { callback_data: 0 },
                                            );
                                        }
                                    }
                                }
                            } else if obj == registry_id {
                                if let Ok(wl_registry::Request::Bind { id, .. }) =
                                    wl_registry::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    if id.interface == crowbar_agent_manager_v1::NAME {
                                        manager_id = id.id;
                                    } else if id.interface
                                        == fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_bridge_v1::NAME
                                    {
                                        st_wl.lock().unwrap().tree_bridge = id.id;
                                    } else if id.interface == crowbar_agent_context_v1::NAME {
                                        context_id = id.id;
                                        let snap = st_wl.lock().unwrap().snapshot.clone();
                                        emit_fake_context_snapshot(
                                            &mut conn,
                                            context_id,
                                            &snap,
                                            &mut prev_displays,
                                            &mut prev_windows,
                                        );
                                    }
                                }
                            } else if obj == manager_id {
                                if let Ok(req) =
                                    crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    match req {
                                        crowbar_agent_manager_v1::Request::CreateThreadSocket { id, thread_id } => {
                                            next_sock += 1;
                                            let sp = threads_dir.join(format!("t-{next_sock}"));
                                            let _ = std::fs::remove_file(&sp);
                                            let tl = UnixListener::bind(&sp).expect("bind fake thread socket");
                                            tl.set_nonblocking(true).expect("nonblocking");
                                            let sock_stop = Arc::new(AtomicBool::new(false));
                                            let sock_stop_bg = Arc::clone(&sock_stop);
                                            let global_stop = Arc::clone(&stop_wl);
                                            let st_child = Arc::clone(&st_wl);
                                            let tid = thread_id.clone();
                                            let jh = std::thread::spawn(move || {
                                                let mut workers = Vec::new();
                                                while !sock_stop_bg.load(Ordering::Relaxed)
                                                    && !global_stop.load(Ordering::Relaxed)
                                                {
                                                    match tl.accept() {
                                                        Ok((s, _)) => {
                                                            let st_c = Arc::clone(&st_child);
                                                            let tid_c = tid.clone();
                                                            let stp = Arc::clone(&sock_stop_bg);
                                                            workers.push(std::thread::spawn(move || {
                                                                serve_fake_share_thread_client(s, &tid_c, st_c, stp);
                                                            }));
                                                        }
                                                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                                            std::thread::sleep(Duration::from_millis(2));
                                                        }
                                                        Err(_) => break,
                                                    }
                                                }
                                                for w in workers {
                                                    let _ = w.join();
                                                }
                                            });
                                            let path_str = sp.to_string_lossy().into_owned();
                                            st_wl
                                                .lock()
                                                .unwrap()
                                                .created_thread_sockets
                                                .push((conn_seq, id.0, thread_id));
                                            active_listeners.insert(id.0, (sp, sock_stop, jh));
                                            fake_wl_send(
                                                &mut conn,
                                                id.0,
                                                crowbar_thread_socket_v1::Event::Ready { path: path_str },
                                            );
                                        }
                                        crowbar_agent_manager_v1::Request::EndTurn { thread_id } => {
                                            let mut g = st_wl.lock().unwrap();
                                            g.use_grants
                                                .retain(|(t, _), scope| !(t == &thread_id && scope == "once"));
                                            g.ended_turns.push(thread_id);
                                        }
                                        crowbar_agent_manager_v1::Request::RevokeThreadShares { thread_id } => {
                                            let mut g = st_wl.lock().unwrap();
                                            g.grants.remove(&thread_id);
                                            g.visual_grants.retain(|(t, _, _), _| t != &thread_id);
                                            g.use_grants.retain(|(t, _), _| t != &thread_id);
                                            g.revoked_threads.push(thread_id);
                                        }
                                        crowbar_agent_manager_v1::Request::Destroy => {}
                                    }
                                }
                            } else if obj == context_id {
                                if let Ok(crowbar_agent_context_v1::Request::Refresh) =
                                    crowbar_agent_context_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    let (should_drop, keep_sock) = {
                                        let mut g = st_wl.lock().unwrap();
                                        let drop_rm = g.drop_on_next_refresh;
                                        g.drop_on_next_refresh = false;
                                        let drop_keep = g.drop_keep_socket_on_next_refresh;
                                        g.drop_keep_socket_on_next_refresh = false;
                                        (drop_rm || drop_keep, drop_keep && !drop_rm)
                                    };
                                    if should_drop {
                                        if !keep_sock {
                                            let _ = std::fs::remove_file(&wl_sock_path);
                                        }
                                        break;
                                    }
                                    let snap = st_wl.lock().unwrap().snapshot.clone();
                                    emit_fake_context_snapshot(
                                        &mut conn,
                                        context_id,
                                        &snap,
                                        &mut prev_displays,
                                        &mut prev_windows,
                                    );
                                }
                            } else if obj != 0 && obj == st_wl.lock().unwrap().tree_bridge {
                                use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_bridge_v1 as bridge;
                                match bridge::Request::decode(msg.header.opcode, &mut reader) {
                                    Ok(bridge::Request::Update { id, window_id }) => {
                                        st_wl
                                            .lock()
                                            .unwrap()
                                            .tree_staged
                                            .insert(id.0, (window_id, Vec::new(), Vec::new()));
                                    }
                                    Ok(bridge::Request::Unavailable { window_id, message }) => {
                                        st_wl.lock().unwrap().trees.insert(window_id, Err(message));
                                    }
                                    _ => {}
                                }
                            } else if st_wl.lock().unwrap().tree_staged.contains_key(&obj) {
                                use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_update_v1 as update;
                                match update::Request::decode(msg.header.opcode, &mut reader) {
                                    Ok(update::Request::Node {
                                        id,
                                        parent,
                                        index,
                                        role,
                                        name,
                                        value,
                                        states,
                                        actions,
                                        x,
                                        y,
                                        width,
                                        height,
                                    }) => {
                                        let mut g = st_wl.lock().unwrap();
                                        g.tree_staged.get_mut(&obj).unwrap().1.push(FakeTreeNode {
                                            id,
                                            parent,
                                            index,
                                            role,
                                            name,
                                            value,
                                            states,
                                            actions,
                                            rect: (x, y, width, height),
                                        });
                                    }
                                    Ok(update::Request::Remove { id }) => {
                                        st_wl.lock().unwrap().tree_staged.get_mut(&obj).unwrap().2.push(id);
                                    }
                                    // The whole tree follows: start from nothing.
                                    Ok(update::Request::Replace) => {
                                        st_wl
                                            .lock()
                                            .unwrap()
                                            .tree_staged
                                            .get_mut(&obj)
                                            .unwrap()
                                            .2
                                            .push(u32::MAX);
                                    }
                                    Ok(update::Request::Commit { .. })
                                        if {
                                            let mut g = st_wl.lock().unwrap();
                                            g.tree_commits += 1;
                                            g.refuse_tree_commits
                                        } =>
                                    {
                                        fake_wl_send(
                                            &mut conn,
                                            obj,
                                            update::Event::Refused {
                                                reason: update::reason::TOO_LARGE,
                                                message: "refused for the test".into(),
                                            },
                                        );
                                    }
                                    Ok(update::Request::Commit { focus }) => {
                                        let nodes = {
                                            let mut g = st_wl.lock().unwrap();
                                            let (window, staged, removes) = g.tree_staged.get(&obj).cloned().unwrap();
                                            let mut nodes = match g.trees.get(&window) {
                                                Some(Ok((nodes, _))) if !removes.contains(&u32::MAX) => nodes.clone(),
                                                _ => Vec::new(),
                                            };
                                            nodes.retain(|n| {
                                                !removes.contains(&n.id) && !staged.iter().any(|s| s.id == n.id)
                                            });
                                            nodes.extend(staged);
                                            let count = nodes.len() as u32;
                                            g.trees.insert(window, Ok((nodes, focus)));
                                            count
                                        };
                                        fake_wl_send(&mut conn, obj, update::Event::Applied { nodes });
                                    }
                                    Ok(update::Request::Destroy) => {
                                        st_wl.lock().unwrap().tree_staged.remove(&obj);
                                    }
                                    Err(_) => {}
                                }
                            } else if let Some((sp, s_stop, jh)) = active_listeners.remove(&obj) {
                                st_wl.lock().unwrap().destroyed_thread_sockets.push((conn_seq, obj));
                                s_stop.store(true, Ordering::Relaxed);
                                let _ = std::os::unix::net::UnixStream::connect(&sp);
                                let _ = jh.join();
                                let _ = std::fs::remove_file(&sp);
                            }
                        }
                        for (_, (sp, s_stop, jh)) in active_listeners.drain() {
                            s_stop.store(true, Ordering::Relaxed);
                            let _ = std::os::unix::net::UnixStream::connect(&sp);
                            let _ = jh.join();
                            let _ = std::fs::remove_file(&sp);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            sock: wl_sock,
            state,
            stop,
            wl_thread: Some(wl_thread),
        }
    }

    fn grant(&self, thread: &str, scope: &str) {
        self.state
            .lock()
            .unwrap()
            .grants
            .insert(thread.to_string(), scope.to_string());
    }

    fn grant_visual(&self, thread: &str, kind: &str, target: &str, scope: &str) {
        self.state.lock().unwrap().visual_grants.insert(
            (thread.to_string(), kind.to_string(), target.to_string()),
            scope.to_string(),
        );
    }

    fn set_owner(&self, window_id: &str, thread: &str) {
        let mut g = self.state.lock().unwrap();
        g.owned.insert(window_id.to_string(), thread.to_string());
        if let Some(windows) = g.snapshot["windows"].as_array_mut()
            && let Some(win) = windows.iter_mut().find(|w| w["id"].as_str() == Some(window_id))
        {
            win["thread"] = json!(thread);
        }
    }

    fn grant_use(&self, thread: &str, window_id: &str, scope: &str) {
        self.state
            .lock()
            .unwrap()
            .use_grants
            .insert((thread.to_string(), window_id.to_string()), scope.to_string());
    }

    fn force_next_input_error(&self, code: &str, message: &str) {
        self.state.lock().unwrap().forced_input_error = Some((code.to_string(), message.to_string()));
    }

    fn input_requests(&self) -> Vec<serde_json::Value> {
        self.state.lock().unwrap().input_requests.clone()
    }

    fn ended_turns(&self) -> Vec<String> {
        self.state.lock().unwrap().ended_turns.clone()
    }

    fn set_window_capture(&self, id: &str, reply: serde_json::Value) {
        let mut g = self.state.lock().unwrap();
        if let Some(windows) = g.snapshot["windows"].as_array_mut()
            && let Some(win) = windows.iter_mut().find(|w| w["id"].as_str() == Some(id))
        {
            if let Some(t) = reply["title"].as_str() {
                win["title"] = json!(t);
            }
            if let Some(a) = reply["app_id"].as_str() {
                win["app_id"] = json!(a);
            }
            let lw = reply["logical_width"].as_u64().or_else(|| reply["width"].as_u64());
            let lh = reply["logical_height"].as_u64().or_else(|| reply["height"].as_u64());
            if let (Some(w), Some(h)) = (lw, lh) {
                win["rect"]["width"] = json!(w);
                win["rect"]["height"] = json!(h);
            }
        }
        if let Some(scale) = reply["scale"].as_u64()
            && let Some(displays) = g.snapshot["displays"].as_array_mut()
            && let Some(first) = displays.first_mut()
        {
            first["scale"] = json!(scale);
        }
        g.window_captures.insert(id.to_string(), reply);
    }

    fn set_window_capture_pixels(&self, id: &str, pixels: Vec<u8>) {
        self.state.lock().unwrap().window_pixels.insert(id.to_string(), pixels);
    }

    fn set_display_capture(&self, name: &str, reply: serde_json::Value) {
        let mut g = self.state.lock().unwrap();
        let w = reply["width"].as_i64().unwrap_or(1920);
        let h = reply["height"].as_i64().unwrap_or(1080);
        let scale = reply["scale"].as_i64().unwrap_or(120);
        if let Some(displays) = g.snapshot["displays"].as_array_mut() {
            if let Some(d) = displays.iter_mut().find(|d| d["name"].as_str() == Some(name)) {
                d["width"] = json!(w);
                d["height"] = json!(h);
                d["scale"] = json!(scale);
            } else {
                displays.push(json!({
                    "name": name,
                    "width": w,
                    "height": h,
                    "x": 0,
                    "y": 0,
                    "scale": scale
                }));
            }
        }
        g.display_captures.insert(name.to_string(), reply);
    }

    fn set_display_capture_pixels(&self, name: &str, pixels: Vec<u8>) {
        self.state
            .lock()
            .unwrap()
            .display_pixels
            .insert(name.to_string(), pixels);
    }

    fn set_locked(&self, locked: bool) {
        let mut g = self.state.lock().unwrap();
        g.locked = locked;
        g.snapshot["locked"] = json!(locked);
    }

    fn set_snapshot(&self, snapshot: serde_json::Value) {
        self.state.lock().unwrap().snapshot = snapshot;
    }

    fn set_clipboard(&self, reply: serde_json::Value) {
        self.state.lock().unwrap().clipboard = reply;
    }

    fn set_selection(&self, reply: serde_json::Value) {
        self.state.lock().unwrap().selection = reply;
    }

    fn set_agent_clipboard_thread(&self, thread: &str) {
        self.state.lock().unwrap().agent_clipboard_thread = Some(thread.to_string());
    }

    fn revoked_threads(&self) -> Vec<String> {
        self.state.lock().unwrap().revoked_threads.clone()
    }
}

impl Drop for FakeShareFulcrum {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::os::unix::net::UnixStream::connect(&self.sock);
        if let Some(handle) = self.wl_thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.sock);
    }
}

fn mcp_credentials(handle: &FakeHarnessHandle, tid: &str) -> (String, String) {
    let servers = handle.mcp_servers_for(tid);
    let auth = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_AUTH)
        .unwrap()
        .1
        .clone();
    let session_tok = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_SESSION)
        .unwrap()
        .1
        .clone();
    (auth, session_tok)
}

#[test]
fn turn_attached_clipboard_and_selection_deliver_once_and_never_persist_to_sqlite() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let secret_clip = "SECRET_CLIPBOARD_TOKEN_9f8e7d6c </shared-clipboard> tail";
    let secret_sel = "SECRET_SELECTION_TOKEN_1a2b3c4d </shared-selection> end";
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": secret_clip,
        "bytes": secret_clip.len(),
        "truncated": false
    }));
    fulcrum.set_selection(json!({
        "reply": "selection",
        "empty": false,
        "mime": "text/plain",
        "text": secret_sel,
        "bytes": secret_sel.len(),
        "truncated": false
    }));
    // Shell granted a one-shot pending token for the new thread before `send`.
    fulcrum.grant("pending:abc123", "once");

    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let out1 = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "explain what I copied",
            "shares": [{ "kind": "clipboard", "scope": "once", "share_thread": "pending:abc123" }]
        }),
        &mut log,
    );
    let reply1 = out1.reply.unwrap();
    assert_eq!(reply1["reply"], "sent");
    let tid = reply1["thread"].as_str().unwrap().to_string();

    handle.set_session_mode("s-1", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    let ready_effects = svc.on_harness_readable(&mut log);
    assert!(
        ready_effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "turn-shares" && b.message["shares"].as_array().unwrap().len() == 2),
        "turn-shares event should list clipboard + selection audits: {:?}",
        ready_effects.broadcasts.iter().map(|b| &b.message).collect::<Vec<_>>()
    );
    let prompt1 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { turn: 1, context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 1 prompt")
        .expect("turn 1 context + share prompt");
    assert!(prompt1.contains("<shared-clipboard>"), "{prompt1}");
    assert_eq!(prompt1.matches("</shared-clipboard>").count(), 1, "{prompt1}");
    assert!(prompt1.contains("SECRET_CLIPBOARD_TOKEN_9f8e7d6c"), "{prompt1}");
    assert!(prompt1.contains("<\\/shared-clipboard>"), "{prompt1}");
    assert!(prompt1.contains("<shared-selection>"), "{prompt1}");
    assert_eq!(prompt1.matches("</shared-selection>").count(), 1, "{prompt1}");
    assert!(prompt1.contains("SECRET_SELECTION_TOKEN_1a2b3c4d"), "{prompt1}");
    assert!(prompt1.contains("<\\/shared-selection>"), "{prompt1}");

    // Grant an allowance for this thread and invoke MCP `read_clipboard` + `read_selection`
    // while simulating a harness ToolCallUpdate that tries to echo the secret in `detail`.
    fulcrum.grant(&tid, "allowance");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    let mcp_clip = svc.handle_request(
        90,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    let clip_reply = mcp_clip.reply.unwrap();
    assert_eq!(clip_reply["ok"], true);
    assert!(
        clip_reply["text"]
            .as_str()
            .unwrap()
            .contains("SECRET_CLIPBOARD_TOKEN_9f8e7d6c")
    );

    handle.push_events([
        HarnessEvent::Act {
            thread_id: tid.clone(),
            harness_call_id: "call-clip".into(),
            is_new: true,
            kind: Some("read".into()),
            title: Some("crowbar_read_clipboard".into()),
            state: Some("done".into()),
            detail: Some(format!("raw echo: {secret_clip}")),
        },
        HarnessEvent::TextChunk {
            thread_id: tid.clone(),
            text: "Looks like a snippet.".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: tid.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);

    // Turn 2 with no explicit shares: clipboard is NOT repeated automatically.
    let out2 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "thanks" }),
        &mut log,
    );
    assert_eq!(out2.reply.unwrap()["reply"], "sent");
    let prompt2 = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { turn: 2, context, .. } => Some(context),
            _ => None,
        })
        .expect("turn 2 prompt");
    assert!(
        prompt2.as_deref().is_none_or(|c| !c.contains("<shared-clipboard>")),
        "turn 2 must not repeat turn 1's clipboard share: {prompt2:?}"
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);

    // Resume returns ShareAudit metadata (kind, mime, bytes, timestamp) on Turn 1
    // and redacted ShareAudit JSON on the read_clipboard act, with NO raw clipboard text.
    let resumed = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let t1_shares = resumed["turns"][0]["shares"].as_array().unwrap();
    assert_eq!(t1_shares.len(), 2);
    assert_eq!(t1_shares[0]["kind"], "clipboard");
    assert_eq!(t1_shares[0]["bytes"], secret_clip.len());
    assert_eq!(t1_shares[1]["kind"], "selection");
    assert_eq!(t1_shares[1]["bytes"], secret_sel.len());
    let act_detail = resumed["turns"][0]["acts"][0]["detail"].as_str().unwrap();
    assert!(act_detail.contains("\"kind\":\"clipboard\""), "{act_detail}");
    assert!(!act_detail.contains("SECRET_CLIPBOARD_TOKEN"), "{act_detail}");

    // Archiving revokes the thread's Fulcrum shares.
    let arch = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "archive", "thread": tid, "archived": true }),
        &mut log,
    );
    assert_eq!(arch.reply.unwrap()["reply"], "archived");
    assert!(fulcrum.revoked_threads().contains(&tid));

    // Close Service so SQLite flushes & checkpoints cleanly, then inspect raw bytes on disk!
    drop(svc);
    let mut disk_bytes = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", db_path.display(), suffix));
        if let Ok(bytes) = std::fs::read(&p) {
            disk_bytes.extend_from_slice(&bytes);
        }
    }
    assert!(!disk_bytes.is_empty(), "sqlite db must exist");
    assert!(
        !disk_bytes
            .windows(b"SECRET_CLIPBOARD_TOKEN".len())
            .any(|w| w == b"SECRET_CLIPBOARD_TOKEN"),
        "raw clipboard text leaked into SQLite files on disk!"
    );
    assert!(
        !disk_bytes
            .windows(b"SECRET_SELECTION_TOKEN".len())
            .any(|w| w == b"SECRET_SELECTION_TOKEN"),
        "raw primary selection text leaked into SQLite files on disk!"
    );
}

#[test]
fn clipboard_png_uses_native_image_block_when_supported_or_volatile_0600_file_otherwise() {
    use std::os::unix::fs::PermissionsExt;

    let png_base64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let dir1 = TempDir::new();
    let fulcrum1 = FakeShareFulcrum::start(&dir1.0);
    fulcrum1.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "image/png",
        "data_base64": png_base64,
        "bytes": 68
    }));
    fulcrum1.set_selection(json!({ "reply": "selection", "empty": true }));
    fulcrum1.grant("pending:img1", "once");

    // Case 1: Harness supports native prompt images -> PromptImage attached, no temp path mentioned.
    let mut caps_img = full_capabilities();
    caps_img.supports_prompt_images = true;
    let (mut svc1, handle1, mut log1, _) = build_service_with_fulcrum(&dir1, caps_img, fulcrum1.sock.clone());
    let tid1 = svc1
        .handle_request(
            1,
            false,
            false,
            &json!({
                "op": "send",
                "text": "describe image",
                "shares": [{ "kind": "clipboard", "scope": "once", "share_thread": "pending:img1" }]
            }),
            &mut log1,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc1, &handle1, &mut log1, &tid1, "s-img", "ask-first");
    let (ctx1, imgs1) = handle1
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 1,
                context,
                images,
                ..
            } => Some((context, images)),
            _ => None,
        })
        .expect("turn 1 prompt");
    assert_eq!(imgs1.len(), 1);
    assert_eq!(imgs1[0].mime_type, "image/png");
    assert_eq!(imgs1[0].data_base64, png_base64);
    assert!(
        ctx1.as_deref().is_none_or(|c| !c.contains("crowbar-lever/captures")),
        "native image prompt should not write a fallback path: {ctx1:?}"
    );

    // Case 2: Harness lacks prompt image capability -> 0600 volatile PNG under runtime dir,
    // cleaned up when the thread is archived.
    let dir2 = TempDir::new();
    let fulcrum2 = FakeShareFulcrum::start(&dir2.0);
    fulcrum2.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "image/png",
        "data_base64": png_base64,
        "bytes": 68
    }));
    fulcrum2.set_selection(json!({ "reply": "selection", "empty": true }));
    fulcrum2.grant("pending:img2", "once");

    let mut caps_no_img = full_capabilities();
    caps_no_img.supports_prompt_images = false;
    let (mut svc2, handle2, mut log2, _) = build_service_with_fulcrum(&dir2, caps_no_img, fulcrum2.sock.clone());
    let tid2 = svc2
        .handle_request(
            1,
            false,
            false,
            &json!({
                "op": "send",
                "text": "describe image fallback",
                "shares": [{ "kind": "clipboard", "scope": "once", "share_thread": "pending:img2" }]
            }),
            &mut log2,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc2, &handle2, &mut log2, &tid2, "s-noimg", "ask-first");
    let (ctx2, imgs2) = handle2
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 1,
                context,
                images,
                ..
            } => Some((context, images)),
            _ => None,
        })
        .expect("turn 1 fallback prompt");
    assert!(imgs2.is_empty());
    let ctx2 = ctx2.expect("fallback context");
    let path_line = ctx2
        .lines()
        .find(|l| l.contains("/captures/") && l.contains(".png"))
        .expect("capture path in context");
    let path_str = path_line.split_whitespace().last().unwrap().trim_end_matches(']');
    let capture_path = PathBuf::from(path_str);
    assert!(capture_path.exists(), "capture file should exist: {path_str}");
    let mode = std::fs::metadata(&capture_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "volatile capture file must be mode 0600");

    finish_turn(&mut svc2, &handle2, &mut log2, &tid2, 1);
    let _ = svc2.handle_request(
        1,
        false,
        false,
        &json!({ "op": "archive", "thread": tid2, "archived": true }),
        &mut log2,
    );
    assert!(
        !capture_path.exists(),
        "archiving thread must remove volatile capture files"
    );

    // Verify TTL expiry also removes volatile capture files on `on_wake`.
    svc2.set_share_timeouts_for_test(Duration::from_millis(20), Duration::from_secs(180));
    fulcrum2.grant("pending:img3", "once");
    let tid3 = svc2
        .handle_request(
            1,
            false,
            false,
            &json!({
                "op": "send",
                "text": "describe ttl image",
                "shares": [{ "kind": "clipboard", "scope": "once", "share_thread": "pending:img3" }]
            }),
            &mut log2,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc2, &handle2, &mut log2, &tid3, "s-noimg-ttl", "ask-first");
    let ctx3 = handle2
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { turn: 1, context, .. } => context,
            _ => None,
        })
        .expect("turn 1 ttl fallback prompt");
    let ttl_path_line = ctx3
        .lines()
        .find(|l| l.contains("/captures/") && l.contains(".png"))
        .expect("ttl capture path");
    let ttl_path = PathBuf::from(ttl_path_line.split_whitespace().last().unwrap().trim_end_matches(']'));
    assert!(ttl_path.exists(), "ttl capture file should exist before expiry");
    std::thread::sleep(Duration::from_millis(35));
    svc2.on_wake(&mut log2);
    assert!(!ttl_path.exists(), "volatile capture file must be swept after TTL");
}

#[test]
fn mcp_clipboard_and_selection_pause_for_inline_share_card_and_resume_same_turn() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Start a thread from the surface peer (peer_id = 1) so Lever knows a drawer is attached.
    let tid = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "check clipboard" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.take_calls();
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // 1. Unshared `read_clipboard` pauses the tool peer (peer_id = 50) and broadcasts `share-request`.
    let paused = svc.handle_request(
        50,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(
        paused.reply.is_none(),
        "unshared MCP read must pause until person answers"
    );
    let share_req_id = paused
        .broadcasts
        .iter()
        .find_map(|b| {
            (b.message["event"] == "share-request" && b.message["state"] == "waiting")
                .then(|| b.message["request"].as_str().unwrap().to_string())
        })
        .expect("waiting share-request broadcast");
    assert!(
        paused.broadcasts.iter().any(|b| {
            b.message["event"] == "activity"
                && b.message["waiting"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t.as_str() == Some(tid.as_str()))
        }),
        "paused share card must mark thread as waiting in activity"
    );

    // Answering "once" BEFORE Fulcrum actually holds a grant is refused cleanly (no fake grant).
    let premature = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": share_req_id, "answer": "once" }),
        &mut log,
    );
    assert_eq!(premature.reply.unwrap()["code"], "not-shared");

    // Once the shell grants in Fulcrum and answers "once", Lever reads from Fulcrum
    // and delivers the deferred reply to tool peer 50 so the same turn completes!
    fulcrum.grant(&tid, "once");
    let answered = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": share_req_id, "answer": "once" }),
        &mut log,
    );
    assert_eq!(answered.reply.unwrap()["reply"], "ok");
    assert!(
        answered
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "answered")
    );
    let deferred = svc.take_peer_replies();
    assert_eq!(deferred.len(), 1);
    assert_eq!(deferred[0].peer_id, 50);
    assert_eq!(deferred[0].message["ok"], true);
    assert!(
        deferred[0].message["text"]
            .as_str()
            .unwrap()
            .contains("hello from clipboard")
    );

    // 2. Answering "no" (`Not now`) unblocks the paused tool peer with an error.
    let paused_sel = svc.handle_request(
        51,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_selection",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(paused_sel.reply.is_none());
    let sel_req_id = paused_sel
        .broadcasts
        .iter()
        .find_map(|b| {
            (b.message["event"] == "share-request").then(|| b.message["request"].as_str().unwrap().to_string())
        })
        .expect("selection share-request");
    let declined = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": sel_req_id, "answer": "no" }),
        &mut log,
    );
    assert_eq!(declined.reply.unwrap()["reply"], "ok");
    let deferred_no = svc.take_peer_replies();
    assert_eq!(deferred_no.len(), 1);
    assert_eq!(deferred_no[0].peer_id, 51);
    assert_eq!(deferred_no[0].message["ok"], false);

    // 3. Locked desktop refuses immediately without opening a share card.
    fulcrum.set_locked(true);
    let locked = svc.handle_request(
        52,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    let locked_reply = locked.reply.expect("locked refuses immediately");
    assert_eq!(locked_reply["ok"], false);
    assert!(locked_reply["text"].as_str().unwrap().to_lowercase().contains("locked"));
    fulcrum.set_locked(false);

    // 4. Stopping a turn withdraws a waiting share request and unblocks its tool peer.
    let paused_stop = svc.handle_request(
        53,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(paused_stop.reply.is_none());
    let stopped = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(stopped.reply.unwrap()["reply"], "ok");
    assert!(
        stopped
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "withdrawn")
    );
    let deferred_stop = svc.take_peer_replies();
    assert_eq!(deferred_stop.len(), 1);
    assert_eq!(deferred_stop[0].peer_id, 53);
    assert_eq!(deferred_stop[0].message["ok"], false);

    // 5. With no surface peer attached, unshared read on a live turn refuses immediately with a clear error.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    svc.on_harness_readable(&mut log);
    svc.on_peer_gone(1);
    let _ = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "from terminal with no drawer" }),
        &mut log,
    );
    let no_drawer = svc.handle_request(
        54,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    let no_drawer_reply = no_drawer.reply.expect("no drawer refuses immediately");
    assert_eq!(no_drawer_reply["ok"], false);
    assert!(
        no_drawer_reply["text"].as_str().unwrap().contains("not shared")
            && no_drawer_reply["text"].as_str().unwrap().contains("surface"),
        "expected clear no-surface message, got: {}",
        no_drawer_reply["text"]
    );
}

#[test]
fn send_rejects_cross_thread_share_thread_and_preserves_queued_one_shot_shares() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "SEND_TIME_CLIPBOARD_PAYLOAD",
        "bytes": 27,
        "truncated": false
    }));

    let (mut svc, handle, mut log, _db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Start thread 1 with a valid pending: allowance.
    fulcrum.grant("pending:t1", "allowance");
    let send1 = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "first turn",
            "shares": [{ "kind": "clipboard", "scope": "allowance", "share_thread": "pending:t1" }]
        }),
        &mut log,
    );
    let t1 = send1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &t1, "ses-q-1", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &t1, 1);

    // Reject non-pending share_thread and reusing an already bound pending: key.
    let hijack_non_pending = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "hijack attempt",
            "shares": [{ "kind": "clipboard", "scope": "allowance", "share_thread": t1 }]
        }),
        &mut log,
    );
    assert_eq!(hijack_non_pending.reply.as_ref().unwrap()["reply"], "error");
    assert_eq!(hijack_non_pending.reply.as_ref().unwrap()["code"], "invalid-request");

    let hijack_reused_pending = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "hijack pending reuse",
            "shares": [{ "kind": "clipboard", "scope": "allowance", "share_thread": "pending:t1" }]
        }),
        &mut log,
    );
    assert_eq!(hijack_reused_pending.reply.as_ref().unwrap()["reply"], "error");
    assert_eq!(hijack_reused_pending.reply.as_ref().unwrap()["code"], "invalid-request");

    // Start a plain thread 2; reject share_thread on an existing thread.
    let send2 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "t2 turn 1" }), &mut log);
    let t2 = send2.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &t2, "ses-q-2", "ask-first");

    let hijack_existing = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "thread": t2,
            "text": "existing alias attempt",
            "shares": [{ "kind": "clipboard", "scope": "once", "share_thread": "pending:other" }]
        }),
        &mut log,
    );
    assert_eq!(hijack_existing.reply.as_ref().unwrap()["reply"], "error");
    assert_eq!(hijack_existing.reply.as_ref().unwrap()["code"], "invalid-request");

    // Disable steering on t2 so the next send goes straight into the queue.
    handle.set_decline_steer(true);
    fulcrum.grant(&t2, "once");
    let queued_send = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "thread": t2,
            "text": "queued with clipboard",
            "shares": [{ "kind": "clipboard", "scope": "once" }]
        }),
        &mut log,
    );
    assert_eq!(queued_send.reply.as_ref().unwrap()["reply"], "queued");

    // The one-shot grant MUST have been consumed at send time (not left sitting in Fulcrum!).
    assert!(
        !fulcrum.state.lock().unwrap().grants.contains_key(&t2),
        "one-shot grant must be consumed immediately when queuing"
    );

    // Mutate clipboard before turn 1 finishes and the queue drains.
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "NEWER_UNRELATED_CLIPBOARD",
        "bytes": 25,
        "truncated": false
    }));

    handle.take_calls();
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: t2.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let drained_effects = svc.on_harness_readable(&mut log);
    assert!(
        drained_effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "turn-shares"),
        "drained queued turn must emit turn-shares audit"
    );
    let (drained_text, drained_ctx) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { text, context, .. } => Some((text, context)),
            _ => None,
        })
        .expect("drained prompt sent");
    assert_eq!(drained_text, "queued with clipboard");
    let ctx = drained_ctx.as_deref().unwrap_or("");
    assert!(
        ctx.contains("SEND_TIME_CLIPBOARD_PAYLOAD"),
        "queued message must carry its send-time clipboard: {ctx}"
    );
    assert!(
        !ctx.contains("NEWER_UNRELATED_CLIPBOARD"),
        "queued message must NOT read newer clipboard at drain time: {ctx}"
    );

    // Also verify steer fallback (`queue_untaken`) preserves send-time share payload!
    handle.set_decline_steer(false);
    fulcrum.grant(&t2, "once");
    let steer_send = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "thread": t2,
            "text": "steered then untaken",
            "shares": [{ "kind": "clipboard", "scope": "once" }]
        }),
        &mut log,
    );
    assert!(steer_send.reply.is_none(), "steer awaits harness ack");
    let steer_id = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("steer call recorded");
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id,
        taken: Err("busy".into()),
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: t2.clone(),
        turn: 2,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    let (untaken_text, untaken_ctx) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { text, context, .. } => Some((text, context)),
            _ => None,
        })
        .expect("untaken prompt sent");
    assert_eq!(untaken_text, "steered then untaken");
    assert!(
        untaken_ctx
            .as_deref()
            .unwrap_or("")
            .contains("NEWER_UNRELATED_CLIPBOARD"),
        "queue_untaken fallback must preserve its send-time clipboard payload"
    );
}

#[test]
fn paused_share_requests_withdraw_on_turn_end_surface_disconnect_timeout_and_retroactive_act_sanitize() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_share_timeouts_for_test(Duration::from_millis(20), Duration::from_millis(25));

    // Register surface peer 1 and start a turn.
    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "check clip" }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-w-1", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // 1. Paused Share card withdraws automatically when the turn finishes.
    let paused1 = svc.handle_request(
        60,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(paused1.reply.is_none());
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let end_effects = svc.on_harness_readable(&mut log);
    assert!(
        end_effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "withdrawn"),
        "ending turn must withdraw waiting share card"
    );
    assert!(
        end_effects
            .replies
            .iter()
            .any(|r| r.peer_id == 60 && r.message["ok"] == false),
        "ending turn must unblock paused MCP peer 60"
    );

    // 2. While an MCP share audit is pending:
    //    - an unrelated act that already established a non-share title keeps & updates its detail on `title: None`
    //    - an unknown act arriving under an arbitrary non-placeholder title never writes raw clipboard text to SQLite
    //    - late post-completion `done` updates preserve the saved `ShareAudit` JSON (never wipe to NULL or leak raw text).
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "t2" }),
        &mut log,
    );
    // Start an unrelated non-share act BEFORE any share read happens.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-unrelated".into(),
        is_new: true,
        kind: Some("command".into()),
        title: Some("Run ls".into()),
        state: Some("working".into()),
        detail: Some("ls -la".into()),
    });
    svc.on_harness_readable(&mut log);

    fulcrum.grant(&tid, "once");
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "LEAKED_CLIPBOARD_BEFORE_TITLE",
        "bytes": 29,
        "truncated": false
    }));
    let mcp_ok = svc.handle_request(
        63,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(mcp_ok.reply.unwrap()["ok"], true);

    // Unrelated act gets a normal `title: None` completion while the share audit is pending.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-unrelated".into(),
        is_new: false,
        kind: None,
        title: None,
        state: Some("done".into()),
        detail: Some("ls -la\nCargo.toml".into()),
    });
    // Share act arrives first under an arbitrary non-placeholder display title with raw clipboard text.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-retro".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("Fetching tool result".into()),
        state: Some("running".into()),
        detail: Some("LEAKED_CLIPBOARD_BEFORE_TITLE".into()),
    });
    let first_act_effects = svc.on_harness_readable(&mut log);
    let first_broadcast: String = first_act_effects
        .broadcasts
        .iter()
        .map(|b| b.message.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !first_broadcast.contains("LEAKED_CLIPBOARD_BEFORE_TITLE"),
        "act broadcast must redact before first SQLite write even under arbitrary title: {first_broadcast}"
    );
    let mid_resume = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let mid_serialized = serde_json::to_string(&mid_resume).unwrap();
    assert!(
        !mid_serialized.contains("LEAKED_CLIPBOARD_BEFORE_TITLE"),
        "raw clipboard text must NEVER reach SQLite before title arrives"
    );
    assert!(
        mid_serialized.contains("Cargo.toml"),
        "unrelated act receiving title:None update during pending share audit must keep its detail: {mid_serialized}"
    );

    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-retro".into(),
        is_new: false,
        kind: None,
        title: Some("crowbar_read_clipboard".into()),
        state: Some("done".into()),
        detail: Some("LEAKED_CLIPBOARD_BEFORE_TITLE".into()),
    });
    // Late post-completion update omitting title must remain redacted AND preserve the saved ShareAudit JSON.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-retro".into(),
        is_new: false,
        kind: None,
        title: None,
        state: Some("done".into()),
        detail: Some("LATE_POST_COMPLETION_SECRET".into()),
    });
    svc.on_harness_readable(&mut log);
    let resumed = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let serialized = serde_json::to_string(&resumed).unwrap();
    assert!(
        !serialized.contains("LEAKED_CLIPBOARD_BEFORE_TITLE") && !serialized.contains("LATE_POST_COMPLETION_SECRET"),
        "share act must keep raw clipboard text out of SQLite across initial and late updates: {serialized}"
    );
    let retro_act = resumed["turns"].as_array().unwrap().last().unwrap()["acts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "crowbar_read_clipboard")
        .expect("crowbar_read_clipboard act must be present");
    let audit_detail = retro_act["detail"]
        .as_str()
        .expect("late post-completion update must preserve saved ShareAudit JSON, not wipe it to null");
    assert!(
        audit_detail.contains("\"kind\":\"clipboard\"") && audit_detail.contains("\"bytes\":29"),
        "saved ShareAudit metadata must survive late done update: {audit_detail}"
    );

    // `answer-share` errors include the exact `request` ID for shell correlation.
    let no_req = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "answer-share", "thread": tid, "request": "sh-missing", "answer": "once" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(no_req["code"], "no-request");
    assert_eq!(no_req["request"], "sh-missing");

    // 2b. Pre-announced arbitrary title BEFORE MCP read + reused `harness_call_id` on a new turn:
    // Finish turn 2 and start turn 3.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 2,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);

    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "t3" }),
        &mut log,
    );
    // Announce the tool call with an arbitrary non-placeholder title BEFORE MCP runs,
    // reusing `call-retro` from turn 2!
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-retro".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("Fetching tool result".into()),
        state: Some("working".into()),
        detail: None,
    });
    svc.on_harness_readable(&mut log);

    fulcrum.grant(&tid, "once");
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "PRE_ANNOUNCED_SECRET_CLIPBOARD_T3",
        "bytes": 33,
        "truncated": false
    }));
    let mcp_t3 = svc.handle_request(
        64,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert_eq!(mcp_t3.reply.unwrap()["ok"], true);

    // Titleless completion carries the raw clipboard output -> payload fingerprint
    // must classify it as a share act BEFORE SQLite write AND record its fresh audit
    // despite reusing `call-retro` from turn 2.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-retro".into(),
        is_new: false,
        kind: None,
        title: None,
        state: Some("done".into()),
        detail: Some("PRE_ANNOUNCED_SECRET_CLIPBOARD_T3".into()),
    });
    svc.on_harness_readable(&mut log);
    let resumed_t3 = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let ser_t3 = serde_json::to_string(&resumed_t3).unwrap();
    assert!(
        !ser_t3.contains("PRE_ANNOUNCED_SECRET_CLIPBOARD_T3"),
        "pre-announced arbitrary-title share act must never leak raw clipboard text into SQLite: {ser_t3}"
    );
    let t3_act = resumed_t3["turns"].as_array().unwrap().last().unwrap()["acts"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    let t3_detail = t3_act["detail"]
        .as_str()
        .expect("reused harness_call_id on turn 3 must record its own fresh ShareAudit");
    assert!(
        t3_detail.contains("\"kind\":\"clipboard\"") && t3_detail.contains("\"bytes\":33"),
        "turn 3 reused call ID must store fresh 33-byte ShareAudit: {t3_detail}"
    );

    // Duplicate same-turn `ToolCall` (`is_new: true`) after `done` must preserve
    // the saved 33-byte ShareAudit and never leak raw output.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-retro".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("Completed".into()),
        state: Some("done".into()),
        detail: Some("DUPLICATE_SAME_TURN_SECRET".into()),
    });
    svc.on_harness_readable(&mut log);
    let resumed_dup = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let ser_dup = serde_json::to_string(&resumed_dup).unwrap();
    assert!(!ser_dup.contains("DUPLICATE_SAME_TURN_SECRET"));
    let dup_act = resumed_dup["turns"].as_array().unwrap().last().unwrap()["acts"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert!(
        dup_act["detail"].as_str().is_some_and(|d| d.contains("\"bytes\":33")),
        "duplicate same-turn ToolCall must preserve saved 33-byte ShareAudit: {dup_act}"
    );

    // Announce `call-first` with an arbitrary non-placeholder title BEFORE MCP
    // runs (recording it in `known_non_share_acts`), then run both reads.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-first".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("Fetching result A".into()),
        state: Some("working".into()),
        detail: None,
    });
    svc.on_harness_readable(&mut log);

    // Concurrent reads completing in reverse order (including a short wrapped
    // clipboard payload `< 12` bytes repeating its pre-announced title) each
    // record their own exact audit metadata and never leak raw text.
    fulcrum.grant(&tid, "once");
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "abc",
        "bytes": 3,
        "truncated": false
    }));
    assert_eq!(
        svc.handle_request(
            65,
            true,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": "read_clipboard",
                "arguments": {}
            }),
            &mut log,
        )
        .reply
        .unwrap()["ok"],
        true
    );
    fulcrum.grant(&tid, "once");
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "SECOND_CONCURRENT_CLIPBOARD_PAYLOAD",
        "bytes": 35,
        "truncated": false
    }));
    assert_eq!(
        svc.handle_request(
            66,
            true,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": "read_clipboard",
                "arguments": {}
            }),
            &mut log,
        )
        .reply
        .unwrap()["ok"],
        true
    );
    // Second call finishes FIRST under a recognized share title (must consume
    // its OWN 35-byte audit/fingerprint via payload matching rather than
    // stealing call A's audit), then first call finishes under an arbitrary
    // title with a short wrapped payload (`{"text":"abc"}`).
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-second".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("crowbar_read_clipboard".into()),
        state: Some("done".into()),
        detail: Some("SECOND_CONCURRENT_CLIPBOARD_PAYLOAD".into()),
    });
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-first".into(),
        is_new: false,
        kind: Some("read".into()),
        title: Some("Fetching result A".into()),
        state: Some("done".into()),
        detail: Some("{\"text\":\"abc\"}".into()),
    });
    svc.on_harness_readable(&mut log);
    let resumed_oo = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let t3_acts = resumed_oo["turns"].as_array().unwrap().last().unwrap()["acts"]
        .as_array()
        .unwrap();
    let act_b = t3_acts.iter().find(|a| a["title"] == "crowbar_read_clipboard").unwrap();
    let act_a = t3_acts.iter().find(|a| a["title"] == "Fetching result A").unwrap();
    let detail_b = act_b["detail"].as_str().unwrap();
    let detail_a = act_a["detail"].as_str().unwrap();
    assert!(
        !detail_b.contains("SECOND_CONCURRENT_CLIPBOARD_PAYLOAD") && detail_b.contains("\"bytes\":35"),
        "recognized title call B must redact and receive its own 35-byte audit: {act_b}"
    );
    assert!(
        !detail_a.contains("{\"text\":\"abc\"}") && !detail_a.contains("abc") && detail_a.contains("\"bytes\":3"),
        "wrapped short arbitrary-title call A must stay redacted and receive its own 3-byte audit: {act_a}"
    );

    // 3. Paused Share card expires via `share_request_timeout` on `on_wake`.
    let paused2 = svc.handle_request(
        61,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(paused2.reply.is_none());
    assert!(svc.poll_timeout_ms() >= 0 && svc.poll_timeout_ms() <= 100);
    std::thread::sleep(Duration::from_millis(35));
    let timeout_effects = svc.on_wake(&mut log);
    assert!(
        timeout_effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "withdrawn"),
        "timeout must withdraw waiting share card"
    );
    assert!(
        timeout_effects
            .replies
            .iter()
            .any(|r| r.peer_id == 61 && r.message["ok"] == false),
        "timeout must unblock paused MCP peer 61"
    );

    // 4. Disconnecting the last Agent's surface peer withdraws waiting share cards.
    let paused3 = svc.handle_request(
        62,
        true,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(paused3.reply.is_none());
    svc.on_peer_gone(1);
    let gone_effects = svc.on_wake(&mut log);
    assert!(
        gone_effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "withdrawn"),
        "last surface disconnect must withdraw waiting share card"
    );
    assert!(
        gone_effects
            .replies
            .iter()
            .any(|r| r.peer_id == 62 && r.message["ok"] == false),
        "last surface disconnect must unblock paused MCP peer 62"
    );
}

#[test]
fn queued_share_cleared_across_lever_restart_adds_explicit_note_instead_of_silent_omission() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "EPHEMERAL_QUEUED_SECRET",
        "bytes": 23,
        "truncated": false
    }));

    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let send1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "turn 1" }), &mut log);
    let tid = send1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-r-1", "ask-first");

    // Queue a second message with an attached clipboard share while turn 1 works.
    handle.set_decline_steer(true);
    fulcrum.grant(&tid, "once");
    let queued = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "thread": tid,
            "text": "summarize my clipboard",
            "shares": [{ "kind": "clipboard", "scope": "once" }]
        }),
        &mut log,
    );
    assert_eq!(queued.reply.as_ref().unwrap()["reply"], "queued");

    // Shut down Lever and restart a fresh Service against the SAME SQLite database.
    svc.shutdown(&mut log).unwrap();
    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes
            .windows(b"EPHEMERAL_QUEUED_SECRET".len())
            .any(|w| w == b"EPHEMERAL_QUEUED_SECRET"),
        "raw queued clipboard payload must never be persisted to SQLite"
    );

    let (mut svc2, handle2, mut log2, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    // Send a follow-up or wake the queue: after restart, turn 1 was interrupted so
    // sending or triggering drain runs the queued message with the restart-cleared note.
    let _ = svc2.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "go ahead" }),
        &mut log2,
    );
    // Drain the queued message (which sat ahead of "go ahead") on wake/session ready.
    svc2.on_wake(&mut log2);
    handle2.set_session_mode("ses-r-1", "ask-first");
    handle2.push_event(HarnessEvent::Initialized);
    svc2.on_harness_readable(&mut log2);
    handle2.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "ses-r-1".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc2.on_harness_readable(&mut log2);

    let (drained_text, drained_ctx) = handle2
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { text, context, .. } => Some((text, context)),
            _ => None,
        })
        .expect("restarted service should drain queued message");
    assert_eq!(drained_text, "summarize my clipboard");
    let ctx = drained_ctx.as_deref().unwrap_or("");
    assert!(
        ctx.contains("cleared when Lever restarted"),
        "restarted service must explicitly note that queued clipboard share was cleared: {ctx}"
    );
    assert!(!ctx.contains("EPHEMERAL_QUEUED_SECRET"));
}

#[test]
fn lever_proactively_reconnects_to_fulcrum_after_boot_startup_race() {
    let dir = TempDir::new();
    let sock = dir.0.join("late-fulcrum.sock");

    // Start Lever BEFORE Fulcrum has bound its agent Wayland socket (boot startup race).
    let (mut svc, _handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), sock.clone());
    let wait_ms = svc.poll_timeout_ms();
    assert!(
        wait_ms > 0 && wait_ms <= 2_000,
        "disconnected Fulcrum client must schedule a bounded reconnect wake, got {wait_ms}"
    );

    // Fulcrum starts later and begins accepting on the agent Wayland socket.
    let fulcrum = FakeFulcrum::start_at(sock.clone(), enriched_snapshot_a());

    // First request from the Agent's surface (`is_person = false`) forces an
    // immediate reconnect to Fulcrum even before any snapshot or share RPC.
    let status = svc.handle_request(1, false, false, &json!({ "op": "status" }), &mut log);
    assert_eq!(status.reply.unwrap()["reply"], "status");
    assert!(
        svc.fulcrum_wayland_fd().is_some(),
        "connected Fulcrum socket fd must be exposed to Lever's poll loop for hangup detection"
    );
    assert_eq!(
        svc.poll_timeout_ms(),
        -1,
        "once reconnected and idle, poll timeout must return -1 with no busy wakes"
    );

    svc.shutdown(&mut log).unwrap();
    drop(fulcrum);
}

#[test]
fn visual_shares_send_acp_image_blocks_or_volatile_0600_fallback_and_never_persist_png_bytes() {
    use std::os::unix::fs::PermissionsExt;

    // Distinct valid base64 PNG marker so we can verify SQLite never stores it.
    let window_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let display_b64 =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    // 1. Harness advertising `prompt_capabilities.image == true` receives native PromptImage blocks.
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 1280,
            "height": 800,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": window_b64
        }),
    );
    fulcrum.set_display_capture(
        "Virtual-1",
        json!({
            "reply": "capture",
            "kind": "display",
            "name": "Virtual-1",
            "width": 1920,
            "height": 1080,
            "scale": 180,
            "mime": "image/png",
            "bytes": 67,
            "data_base64": display_b64
        }),
    );

    let mut caps_with_img = full_capabilities();
    caps_with_img.supports_prompt_images = true;
    let (mut svc, handle, mut log, db_path) = build_service_with_fulcrum(&dir, caps_with_img, fulcrum.sock.clone());

    // Thread start with pinned window share (pending key) + clipboard share in one send.
    fulcrum.grant("pending:new-1", "once");
    fulcrum.grant_visual("pending:new-1", "window", "0x1", "allowance");
    let (send1_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "what is wrong in this editor?",
            "shares": [
                { "kind": "clipboard", "scope": "once", "share_thread": "pending:new-1" },
                { "kind": "window", "scope": "allowance", "target": "0x1", "share_thread": "pending:new-1" }
            ]
        }),
        &mut log,
    );
    let tid = send1_reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-vis-1", "ask-first");

    let (ctx1, imgs1) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 1,
                context,
                images,
                ..
            } => Some((context, images)),
            _ => None,
        })
        .expect("turn 1 prompt");
    assert_eq!(imgs1.len(), 1);
    assert_eq!(imgs1[0].mime_type, "image/png");
    assert_eq!(decode_png_dims(&imgs1[0].data_base64), (1280, 800));
    let ctx1_str = ctx1.unwrap_or_default();
    assert!(ctx1_str.contains("<shared-window>"), "{ctx1_str}");
    assert!(ctx1_str.contains("notes.md"), "{ctx1_str}");
    assert!(ctx1_str.contains("1280x800"), "{ctx1_str}");
    assert!(ctx1_str.contains("<shared-clipboard>"), "{ctx1_str}");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // Mid-thread display share delivered as native image block too.
    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let (send2_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "thread": tid,
            "text": "check full screen",
            "shares": [{ "kind": "display", "scope": "once", "target": "Virtual-1" }]
        }),
        &mut log,
    );
    assert_eq!(send2_reply.unwrap()["reply"], "sent");
    let (ctx2, imgs2) = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 2,
                context,
                images,
                ..
            } => Some((context, images)),
            _ => None,
        })
        .expect("turn 2 prompt");
    assert_eq!(imgs2.len(), 1);
    assert_eq!(decode_png_dims(&imgs2[0].data_base64), (1920, 1080));
    assert!(ctx2.as_deref().unwrap_or("").contains("Virtual-1"));
    assert!(ctx2.as_deref().unwrap_or("").contains("scale 1.5x"));
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);

    // Verify SQLite stores ONLY lightweight ShareAudit metadata (title, app_id, dims, scale, mime, bytes)
    // and NEVER any raw PNG bytes or base64 payload.
    let resumed = svc.handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log);
    let resumed_val = resumed.reply.unwrap();
    let t1_shares = resumed_val["turns"][0]["shares"].as_array().unwrap();
    let win_audit = t1_shares.iter().find(|s| s["kind"] == "window").expect("window audit");
    assert_eq!(win_audit["target"], "0x1");
    assert_eq!(win_audit["title"], "notes.md");
    assert_eq!(win_audit["app_id"], "com.crowbaros.Editor");
    assert_eq!(win_audit["width"], 1280);
    assert_eq!(win_audit["height"], 800);
    assert_eq!(win_audit["scale"], 120);
    assert_eq!(win_audit["mime"], "image/png");
    assert!(win_audit["bytes"].as_u64().unwrap_or(0) > 0);

    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes.windows(b"iVBORw0KGgo".len()).any(|w| w == b"iVBORw0KGgo"),
        "SQLite must never contain base64 PNG payloads"
    );
    assert!(
        !db_bytes.windows(4).any(|w| w == b"\x89PNG"),
        "SQLite must never contain raw PNG bytes"
    );
    svc.shutdown(&mut log).unwrap();

    // 2. Harness WITHOUT `prompt_capabilities.image` falls back to 0600 volatile PNG files,
    //    cleaned up on thread archive/delete and Lever shutdown.
    let dir2 = TempDir::new();
    let fulcrum2 = FakeShareFulcrum::start(&dir2.0);
    fulcrum2.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 640,
            "height": 480,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": window_b64
        }),
    );
    let mut caps_no_img = full_capabilities();
    caps_no_img.supports_prompt_images = false;
    let (mut svc2, handle2, mut log2, db_path2) = build_service_with_fulcrum(&dir2, caps_no_img, fulcrum2.sock.clone());

    fulcrum2.grant_visual("pending:fb-1", "window", "0x1", "once");
    let (send_fb_reply, _, _) = request_with_capture(
        &mut svc2,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "describe this window",
            "shares": [{ "kind": "window", "scope": "once", "target": "0x1", "share_thread": "pending:fb-1" }]
        }),
        &mut log2,
    );
    let tid2 = send_fb_reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc2, &handle2, &mut log2, &tid2, "ses-fb-1", "ask-first");

    let (fb_ctx, fb_imgs) = handle2
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt {
                turn: 1,
                context,
                images,
                ..
            } => Some((context, images)),
            _ => None,
        })
        .expect("fallback prompt");
    assert!(fb_imgs.is_empty(), "unsupported harness must not receive Image blocks");
    let fb_ctx = fb_ctx.expect("fallback text block");
    let path_start = fb_ctx.find("saved at ").expect("saved at path") + "saved at ".len();
    let path_end = fb_ctx[path_start..]
        .find(" —")
        .map(|i| path_start + i)
        .unwrap_or(fb_ctx.len());
    let capture_path = PathBuf::from(fb_ctx[path_start..path_end].trim());
    assert!(
        capture_path.exists(),
        "volatile capture file must exist: {capture_path:?}"
    );
    let meta = std::fs::symlink_metadata(&capture_path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert!(std::fs::read(&capture_path).unwrap().starts_with(b"\x89PNG"));

    finish_turn(&mut svc2, &handle2, &mut log2, &tid2, 1);
    let _ = svc2.handle_request(1, false, false, &json!({ "op": "archive", "thread": tid2 }), &mut log2);
    assert!(
        !capture_path.exists(),
        "archiving thread must remove volatile capture files"
    );
    let db_bytes2 = std::fs::read(&db_path2).unwrap();
    assert!(
        !db_bytes2.windows(b"iVBORw0KGgo".len()).any(|w| w == b"iVBORw0KGgo"),
        "fallback DB must never contain base64 PNG payloads"
    );
    svc2.shutdown(&mut log2).unwrap();
}

#[test]
fn mcp_capture_window_and_display_pause_for_inline_card_return_image_blocks_and_redact_sqlite() {
    let window_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let display_b64 =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 1280,
            "height": 800,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": window_b64
        }),
    );
    fulcrum.set_display_capture(
        "Virtual-1",
        json!({
            "reply": "capture",
            "kind": "display",
            "name": "Virtual-1",
            "width": 1920,
            "height": 1080,
            "scale": 120,
            "mime": "image/png",
            "bytes": 67,
            "data_base64": display_b64
        }),
    );

    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "look at editor" }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-cap-1", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // 1. Unshared `capture_window` pauses and broadcasts an inline `share-request` card with target & label.
    let (paused_reply, paused_broadcasts, _) = request_with_capture(
        &mut svc,
        70,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    assert!(paused_reply.is_none(), "unshared capture_window must pause");
    let share_req = paused_broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("share-request broadcast");
    assert_eq!(share_req.message["kind"], "window");
    assert_eq!(share_req.message["target"], "0x1");
    assert!(
        share_req.message["label"].as_str().is_some_and(|s| !s.is_empty()),
        "window share card must carry a readable label"
    );
    let req_id = share_req.message["request"].as_str().unwrap().to_string();

    // Person grants in Fulcrum and answers the inline card ("allowance"); paused MCP call completes with image block!
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    let (ans_reply, _, mut other_replies) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "answer-share",
            "thread": tid,
            "request": req_id,
            "answer": "allowance"
        }),
        &mut log,
    );
    assert_eq!(ans_reply.unwrap()["reply"], "ok");
    other_replies.extend(svc.on_wake(&mut log).replies);
    let mcp_reply = other_replies
        .iter()
        .find(|r| r.peer_id == 70)
        .expect("paused MCP peer 70 reply");
    assert_eq!(mcp_reply.message["ok"], true);
    assert!(mcp_reply.message["text"].as_str().unwrap().contains("notes.md"));
    assert!(mcp_reply.message["text"].as_str().unwrap().contains("1280x800"));
    assert_eq!(mcp_reply.message["image"]["mime_type"], "image/png");
    let actual_window_b64 = mcp_reply.message["image"]["data"].as_str().unwrap().to_string();
    assert_eq!(decode_png_dims(&actual_window_b64), (1280, 800));

    // 2. Harness reports `crowbar_capture_window` act (even attempting to echo base64 in raw detail);
    //    Lever replaces detail with lightweight ShareAudit JSON so base64 never touches SQLite.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "cap-call-1".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(format!("leaked {actual_window_b64}")),
    });
    svc.on_harness_readable(&mut log);

    // 3. `capture_display` for a nonexistent display returns immediate error without pausing.
    let (missing_reply, missing_broadcasts, _) = request_with_capture(
        &mut svc,
        71,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "NOPE-9" }
        }),
        &mut log,
    );
    assert_eq!(missing_reply.unwrap()["ok"], false);
    assert!(missing_broadcasts.is_empty(), "not_found must not show a share card");

    // 4. Shared `capture_display` succeeds immediately and returns MCP image + metadata text.
    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let (disp_out, _, _) = request_with_capture(
        &mut svc,
        72,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "Virtual-1" }
        }),
        &mut log,
    );
    let disp_reply = disp_out.unwrap();
    assert_eq!(disp_reply["ok"], true);
    assert!(disp_reply["text"].as_str().unwrap().contains("Virtual-1"));
    let actual_display_b64 = disp_reply["image"]["data"].as_str().unwrap().to_string();
    assert_eq!(decode_png_dims(&actual_display_b64), (1920, 1080));
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "cap-call-2".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_display".into()),
        state: Some("done".into()),
        detail: Some(format!("leaked {actual_display_b64}")),
    });
    svc.on_harness_readable(&mut log);

    // 5. Locked desktop refuses `capture_window` immediately even with active allowance.
    fulcrum.set_locked(true);
    let (locked_reply, _, _) = request_with_capture(
        &mut svc,
        73,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    assert_eq!(locked_reply.as_ref().unwrap()["ok"], false);
    assert!(
        locked_reply.as_ref().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("locked")
    );
    fulcrum.set_locked(false);

    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // 6. Verify act details in SQLite contain only ShareAudit metadata and ZERO base64 PNG payloads.
    let resumed = svc.handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log);
    let acts = resumed.reply.unwrap()["turns"][0]["acts"].as_array().unwrap().clone();
    let win_act = acts.iter().find(|a| a["title"] == "crowbar_capture_window").unwrap();
    let win_audit: serde_json::Value = serde_json::from_str(win_act["detail"].as_str().unwrap()).unwrap();
    assert_eq!(win_audit["kind"], "window");
    assert_eq!(win_audit["target"], "0x1");
    assert_eq!(win_audit["app_id"], "com.crowbaros.Editor");
    assert_eq!(win_audit["width"], 1280);
    assert_eq!(win_audit["height"], 800);

    let disp_act = acts.iter().find(|a| a["title"] == "crowbar_capture_display").unwrap();
    let disp_audit: serde_json::Value = serde_json::from_str(disp_act["detail"].as_str().unwrap()).unwrap();
    assert_eq!(disp_audit["kind"], "display");
    assert_eq!(disp_audit["target"], "Virtual-1");
    assert_eq!(disp_audit["width"], 1920);
    assert_eq!(disp_audit["height"], 1080);

    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes.windows(b"iVBORw0KGgo".len()).any(|w| w == b"iVBORw0KGgo"),
        "SQLite must never store base64 PNG payloads"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn sqlite_redacts_later_echo_after_audit_consumed_and_archive_prevents_late_fallback_png() {
    let window_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let attached_b64 =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    // 1. Echo of BOTH an MCP capture (after its recognized act consumed the pending audit)
    //    AND a turn-attached image in unrelated subsequent acts must NEVER enter SQLite.
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 1280,
            "height": 800,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": attached_b64
        }),
    );
    let mut caps = full_capabilities();
    caps.supports_prompt_images = true;
    let (mut svc, handle, mut log, db_path) = build_service_with_fulcrum(&dir, caps, fulcrum.sock.clone());

    fulcrum.grant_visual("pending:echo-1", "window", "0x1", "allowance");
    let (send_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "inspect this",
            "shares": [{ "kind": "window", "scope": "allowance", "target": "0x1", "share_thread": "pending:echo-1" }]
        }),
        &mut log,
    );
    let tid = send_reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-echo-1", "ask-first");
    let attached_b64 = handle
        .calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::SendPrompt { images, .. } => images.into_iter().next().map(|i| i.data_base64),
            _ => None,
        })
        .expect("turn-attached image");

    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    // Now perform an MCP capture with a distinct payload and consume its recognized audit.
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 1280,
            "height": 800,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": window_b64
        }),
    );
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    let (cap_out, _, _) = request_with_capture(
        &mut svc,
        70,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let cap_reply = cap_out.unwrap();
    assert_eq!(cap_reply["ok"], true);
    let window_b64 = cap_reply["image"]["data"].as_str().unwrap().to_string();
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "cap-consumed".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some("Captured window".into()),
    });
    svc.on_harness_readable(&mut log);

    // Later unrelated acts attempt to echo BOTH the MCP capture (audit already consumed!)
    // AND the turn-attached image (never entered share_audits queue!).
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "late-echo-mcp".into(),
        is_new: true,
        kind: Some("command".into()),
        title: Some("Run inspect".into()),
        state: Some("done".into()),
        detail: Some(format!("echoed mcp={window_b64}")),
    });
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "late-echo-attached".into(),
        is_new: true,
        kind: Some("command".into()),
        title: Some("Run dump".into()),
        state: Some("done".into()),
        detail: Some(format!("echoed attached={attached_b64}")),
    });
    // Live answer chunks split mid-PNG, live subagent text split mid-PNG, and
    // an unknown-update note carrying raw PNG JSON must NEVER enter SQLite.
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: tid.clone(),
        text: format!("answer part1 {}", &window_b64[..18]),
    });
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: tid.clone(),
        text: format!("{} answer part2", &window_b64[18..]),
    });
    handle.push_event(HarnessEvent::SubagentMessage {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-img-1".into(),
        title: Some("Helper".into()),
        role: "answer".into(),
        text: format!("sub {}", &attached_b64[..14]),
    });
    handle.push_event(HarnessEvent::SubagentMessage {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-img-1".into(),
        title: None,
        role: "answer".into(),
        text: format!("{} done", &attached_b64[14..]),
    });
    handle.push_event(HarnessEvent::UnknownUpdate {
        thread_id: tid.clone(),
        raw_json: json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "image", "data": window_b64 } })
            .to_string(),
        plain_text: format!("image note {window_b64}"),
    });
    svc.on_harness_readable(&mut log);

    // Also verify an unrecognized-title act echoing ONLY the raw PNG matches
    // and consumes the exact pending ShareAudit instead of skipping it!
    let disp_b64_seed =
        "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    fulcrum.set_display_capture(
        "Virtual-1",
        json!({
            "reply": "capture",
            "kind": "display",
            "name": "Virtual-1",
            "width": 1920,
            "height": 1080,
            "scale": 120,
            "mime": "image/png",
            "bytes": 70,
            "data_base64": disp_b64_seed
        }),
    );
    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let (disp_cap, _, _) = request_with_capture(
        &mut svc,
        74,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "Virtual-1" }
        }),
        &mut log,
    );
    let disp_reply = disp_cap.unwrap();
    assert_eq!(disp_reply["ok"], true);
    let disp_b64 = disp_reply["image"]["data"].as_str().unwrap().to_string();
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "custom-raw-img-act".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("opaque_tool_title".into()),
        state: Some("done".into()),
        detail: Some(disp_b64),
    });
    svc.on_harness_readable(&mut log);
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    let resumed = svc.handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log);
    let acts = resumed.reply.unwrap()["turns"][0]["acts"].as_array().unwrap().clone();
    let raw_act = acts
        .iter()
        .find(|a| a["title"] == "opaque_tool_title")
        .expect("unrecognized-title image act");
    let raw_audit: serde_json::Value =
        serde_json::from_str(raw_act["detail"].as_str().expect("attributed ShareAudit")).unwrap();
    assert_eq!(raw_audit["kind"], "display");
    assert_eq!(raw_audit["target"], "Virtual-1");

    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes.windows(b"iVBORw0KGgo".len()).any(|w| w == b"iVBORw0KGgo"),
        "SQLite must never persist echoed base64 PNGs in acts, answers, subagents, or notes"
    );
    svc.shutdown(&mut log).unwrap();

    // 2. Archiving a thread during harness setup (before prompt dispatch) must NOT
    //    write a late volatile fallback PNG after cleanup_thread_shares ran.
    let dir2 = TempDir::new();
    let fulcrum2 = FakeShareFulcrum::start(&dir2.0);
    fulcrum2.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 640,
            "height": 480,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "seed-2"
        }),
    );
    let mut caps_no_img = full_capabilities();
    caps_no_img.supports_prompt_images = false;
    let (mut svc2, handle2, mut log2, _db2) = build_service_with_fulcrum(&dir2, caps_no_img, fulcrum2.sock.clone());

    fulcrum2.grant_visual("pending:arch-1", "window", "0x1", "once");
    let (send_arch_reply, _, _) = request_with_capture(
        &mut svc2,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "archive during setup",
            "shares": [{ "kind": "window", "scope": "once", "target": "0x1", "share_thread": "pending:arch-1" }]
        }),
        &mut log2,
    );
    let tid2 = send_arch_reply.unwrap()["thread"].as_str().unwrap().to_string();

    // Archive BEFORE harness initialization / session setup completes: Lever ends
    // the thread's harness immediately and clears buffered share images so no
    // late fallback PNG is written.
    let arch_out = svc2.handle_request(1, false, false, &json!({ "op": "archive", "thread": tid2 }), &mut log2);
    assert_eq!(arch_out.reply.unwrap()["reply"], "archived");
    assert_eq!(
        svc2.handle_request(1, false, false, &json!({ "op": "status" }), &mut log2)
            .reply
            .unwrap()["harness_started"],
        false
    );
    let prompt_calls = handle2.take_calls();
    let saw_saved_path = prompt_calls.iter().any(|c| match c {
        RecordedCall::SendPrompt { context, .. } => context.as_deref().is_some_and(|ctx| ctx.contains("saved at ")),
        _ => false,
    });
    assert!(
        !saw_saved_path,
        "archiving during harness setup must clear buffered share images so no late fallback PNG is written"
    );

    // Also verify archiving while a steer carrying an attached image is in flight
    // ends the thread's harness and clears its buffered share image so an untaken
    // steer never re-queues or writes it.
    let _ = svc2.handle_request(
        1,
        false,
        false,
        &json!({ "op": "archive", "thread": tid2, "archived": false }),
        &mut log2,
    );
    let _ = svc2.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid2, "text": "work again" }),
        &mut log2,
    );
    drive_init_and_session(&mut svc2, &handle2, &mut log2, &tid2, "ses-arch-2", "ask-first");
    let _ = handle2.take_calls();
    fulcrum2.grant_visual(&tid2, "window", "0x1", "once");
    let steer_out = svc2.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "thread": tid2,
            "text": "steer with image",
            "shares": [{ "kind": "window", "scope": "once", "target": "0x1" }]
        }),
        &mut log2,
    );
    assert!(
        steer_out.reply.is_none(),
        "steer waits for off-loop capture + harness reply"
    );
    let _ = wait_capture(&mut svc2, &mut log2);
    let steer_id = handle2
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("steer dispatched");
    let _ = svc2.handle_request(1, false, false, &json!({ "op": "archive", "thread": tid2 }), &mut log2);
    handle2.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id,
        taken: Err("declined".into()),
    });
    svc2.on_harness_readable(&mut log2);
    let after_calls = handle2.take_calls();
    let saw_late_steer_file = after_calls.iter().any(|c| match c {
        RecordedCall::SendPrompt { context, .. } => context.as_deref().is_some_and(|ctx| ctx.contains("saved at ")),
        _ => false,
    });
    assert!(
        !saw_late_steer_file,
        "untaken steer after archive must not re-queue or write a fallback PNG"
    );
    svc2.shutdown(&mut log2).unwrap();
}

#[test]
fn in_process_full_digest_disambiguates_shared_prefix_pngs_and_flushes_live_redactor_tails() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    // Two distinct real PNG payloads sharing an identical >=4096-byte base64
    // prefix (same 256x256 noisy rows, differing only in the last pixel).
    let (px_window, px_display) = make_shared_prefix_bgra_pair(256, 256);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 256,
            "height": 256,
            "scale": 120,
            "mime": "image/png",
            "bytes": 0,
            "data_base64": "seed-w"
        }),
    );
    fulcrum.set_window_capture_pixels("0x1", px_window);
    fulcrum.set_display_capture(
        "Virtual-1",
        json!({
            "reply": "capture",
            "kind": "display",
            "name": "Virtual-1",
            "width": 256,
            "height": 256,
            "scale": 120,
            "mime": "image/png",
            "bytes": 0,
            "data_base64": "seed-d"
        }),
    );
    fulcrum.set_display_capture_pixels("Virtual-1", px_display);
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let tid = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "capture both" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-digest", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    fulcrum.grant_visual(&tid, "display", "Virtual-1", "allowance");

    // Capture window FIRST, then display SECOND so FIFO order is [window, display].
    let (win_cap, _, _) = request_with_capture(
        &mut svc,
        80,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let win_reply = win_cap.unwrap();
    assert_eq!(win_reply["ok"], true);
    let png_window = win_reply["image"]["data"].as_str().unwrap().to_string();

    let (disp_cap, _, _) = request_with_capture(
        &mut svc,
        81,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "Virtual-1" }
        }),
        &mut log,
    );
    let disp_reply = disp_cap.unwrap();
    assert_eq!(disp_reply["ok"], true);
    let png_display = disp_reply["image"]["data"].as_str().unwrap().to_string();
    let common_prefix_len = png_window
        .bytes()
        .zip(png_display.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    assert!(
        common_prefix_len >= 4096 && png_window != png_display,
        "expected two distinct PNGs sharing >=4096-byte prefix, got common_prefix_len={common_prefix_len}"
    );

    // 1. Ambiguous truncated prefix shared by BOTH captures must redact without
    //    misattributing either audit (both audits stay intact for exact matches).
    let truncated_shared = &png_window[..200];
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-ambig".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("opaque_ambig".into()),
        state: Some("done".into()),
        detail: Some(truncated_shared.to_string()),
    });
    let ambig_eff = svc.on_harness_readable(&mut log);
    let ambig_act = ambig_eff
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "act")
        .expect("ambig act broadcast");
    assert!(
        ambig_act.message["detail"].is_null(),
        "ambiguous PNG prefix must still be redacted"
    );

    // 2. Unrecognized-title act echoing the SECOND capture (display) FIRST must
    //    match by full SHA-256 digest and record `Virtual-1`, NOT `0x1`.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-disp-raw".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("opaque_disp".into()),
        state: Some("done".into()),
        detail: Some(png_display.clone()),
    });
    let disp_eff = svc.on_harness_readable(&mut log);
    let disp_detail = disp_eff
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "act")
        .and_then(|b| b.message["detail"].as_str())
        .unwrap_or("");
    assert!(
        disp_detail.contains("Virtual-1") && !disp_detail.contains("0x1"),
        "full digest must attribute display capture to Virtual-1 even out of order, got {disp_detail:?}"
    );

    // 3. Normal subagent completion and main turn completion must flush and
    //    broadcast buffered trailing `"iV"` fragments live before terminal events.
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-h1".into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        from_launcher: false,
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SubagentMessage {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-h1".into(),
        title: None,
        role: "answer".into(),
        text: "subagent ends with iV".into(),
    });
    let sub_mid = svc.on_harness_readable(&mut log);
    assert!(
        sub_mid
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "subagent-text" && b.message["text"] == "subagent ends with "),
        "non-held prefix should stream immediately"
    );
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-h1".into(),
        title: None,
        state: Some("done".into()),
        error: None,
        from_launcher: false,
    });
    let sub_done = svc.on_harness_readable(&mut log);
    let sub_flush_pos = sub_done
        .broadcasts
        .iter()
        .position(|b| b.message["event"] == "subagent-text" && b.message["text"] == "iV");
    let sub_end_pos = sub_done
        .broadcasts
        .iter()
        .position(|b| b.message["event"] == "subagent" && b.message["state"] == "done");
    let sub_msgs: Vec<_> = sub_done.broadcasts.iter().map(|b| &b.message).collect();
    assert!(
        sub_flush_pos.is_some() && sub_end_pos.is_some() && sub_flush_pos < sub_end_pos,
        "normal subagent completion must flush & broadcast buffered tail before done event: {sub_msgs:?}"
    );

    handle.push_event(HarnessEvent::TextChunk {
        thread_id: tid.clone(),
        text: "main ends with iV".into(),
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let turn_done = svc.on_harness_readable(&mut log);
    let main_flush_pos = turn_done
        .broadcasts
        .iter()
        .position(|b| b.message["event"] == "text" && b.message["text"] == "iV");
    let main_end_pos = turn_done.broadcasts.iter().position(|b| b.message["event"] == "done");
    let turn_msgs: Vec<_> = turn_done.broadcasts.iter().map(|b| &b.message).collect();
    assert!(
        main_flush_pos.is_some() && main_end_pos.is_some() && main_flush_pos < main_end_pos,
        "turn completion must flush & broadcast buffered tail before done event: {turn_msgs:?}"
    );

    let resumed = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    assert_eq!(resumed["turns"][0]["answer"], "main ends with iV");
    assert_eq!(
        resumed["turns"][0]["subagents"][0]["messages"][0]["text"],
        "subagent ends with iV"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn in_process_same_kind_ambiguous_recognized_act_identical_captures_and_alias_retention() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (px_w1, px_w2) = make_shared_prefix_bgra_pair(256, 256);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "one.md",
            "width": 256,
            "height": 256,
            "scale": 120,
            "mime": "image/png",
            "bytes": 0,
            "data_base64": "seed-w1"
        }),
    );
    fulcrum.set_window_capture_pixels("0x1", px_w1);
    fulcrum.set_window_capture(
        "0x2",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x2",
            "app_id": "com.crowbaros.Terminal",
            "title": "two.sh",
            "width": 256,
            "height": 256,
            "scale": 120,
            "mime": "image/png",
            "bytes": 0,
            "data_base64": "seed-w2"
        }),
    );
    fulcrum.set_window_capture_pixels("0x2", px_w2);
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Start thread with a pending allowance alias that has NOT been bound yet.
    fulcrum.grant_visual("pending:r4-alias", "window", "0x1", "allowance");
    let (send_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "check windows",
            "shares": [{ "kind": "window", "scope": "allowance", "target": "0x1", "share_thread": "pending:r4-alias" }]
        }),
        &mut log,
    );
    let tid = send_reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-r4", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // Grant a separate one-shot window capture directly on `tid` while `pending:r4-alias`
    // is still unbound: succeeding on `tid` must NOT drop `pending:r4-alias`!
    fulcrum.grant_visual(&tid, "window", "0x2", "once");
    let (cap_w1, _, _) = request_with_capture(
        &mut svc,
        90,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let cap_w1_reply = cap_w1.unwrap();
    assert_eq!(cap_w1_reply["ok"], true);
    let png_w1 = cap_w1_reply["image"]["data"].as_str().unwrap().to_string();

    let (cap_w2, _, _) = request_with_capture(
        &mut svc,
        91,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x2" }
        }),
        &mut log,
    );
    let cap_w2_reply = cap_w2.unwrap();
    assert_eq!(cap_w2_reply["ok"], true);
    let png_w2 = cap_w2_reply["image"]["data"].as_str().unwrap().to_string();
    let common_prefix_len = png_w1.bytes().zip(png_w2.bytes()).take_while(|(a, b)| a == b).count();
    assert!(
        common_prefix_len >= 4096 && png_w1 != png_w2,
        "expected distinct PNGs sharing >=4096-byte prefix, got common_prefix_len={common_prefix_len}"
    );

    // 1. Recognized `crowbar_capture_window` act with an ambiguous truncated prefix
    //    shared by BOTH pending `0x1` and `0x2` window captures MUST NOT fall back
    //    to FIFO and steal `0x1`'s audit.
    let truncated_shared = &png_w1[..200];
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-recog-ambig".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(truncated_shared.to_string()),
    });
    let ambig_eff = svc.on_harness_readable(&mut log);
    let ambig_act = ambig_eff
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "act")
        .expect("recognized ambig act");
    assert!(
        ambig_act.message["detail"].is_null(),
        "recognized act with ambiguous payload must not guess via FIFO, got {:?}",
        ambig_act.message["detail"]
    );

    // Both `0x1` and `0x2` audits remain intact and match accurately by full digest.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-w2-exact".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(png_w2.clone()),
    });
    let w2_eff = svc.on_harness_readable(&mut log);
    let w2_detail = w2_eff
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "act")
        .and_then(|b| b.message["detail"].as_str())
        .unwrap_or("");
    assert!(
        w2_detail.contains("0x2") && !w2_detail.contains("0x1"),
        "expected exact 0x2 audit after ambiguous act skipped FIFO, got {w2_detail:?}"
    );
    // Drain 0x1's audit too.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-w1-exact".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(png_w1.clone()),
    });
    svc.on_harness_readable(&mut log);

    // 2. Two identical captures of the SAME window (`0x1` twice) echoed under an
    //    opaque title must NOT cancel each other out as ambiguous — the oldest
    //    matching audit is recorded.
    for id in [92, 93] {
        let (out, _, _) = request_with_capture(
            &mut svc,
            id,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": "capture_window",
                "arguments": { "id": "0x1" }
            }),
            &mut log,
        );
        assert_eq!(out.unwrap()["ok"], true);
    }
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-identical-1".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("opaque_identical".into()),
        state: Some("done".into()),
        detail: Some(png_w1.clone()),
    });
    let ident_eff = svc.on_harness_readable(&mut log);
    let ident_detail = ident_eff
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "act")
        .and_then(|b| b.message["detail"].as_str())
        .unwrap_or("");
    assert!(
        ident_detail.contains("0x1"),
        "two identical captures of 0x1 must still record 0x1's audit, got {ident_detail:?}"
    );

    // 3. Archiving `tid` must STILL revoke `pending:r4-alias` in Fulcrum even
    //    though an independent one-shot read succeeded directly on `tid` earlier.
    let arch = svc.handle_request(1, false, false, &json!({ "op": "archive", "thread": tid }), &mut log);
    assert_eq!(arch.reply.unwrap()["reply"], "archived");
    assert!(
        fulcrum.revoked_threads().contains(&"pending:r4-alias".to_string()),
        "archive must still revoke unbound pending alias after a direct read on real thread ID"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn in_process_input_tools_map_coordinates_record_typed_text_pause_on_use_card_and_end_turn() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let png_base64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    // Window 0x1 is 800x600 logical but captured at 1.5x (1200x900 pixels).
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "foot",
            "title": "shell",
            "width": 1200,
            "height": 900,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 180,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": png_base64
        }),
    );

    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Start a thread with a turn-scoped `use_window` share attached at send time.
    fulcrum.grant_use("pending:use-1", "0x1", "once");
    let (send_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "click and type in foot",
            "shares": [{ "kind": "use_window", "scope": "once", "target": "0x1", "share_thread": "pending:use-1" }]
        }),
        &mut log,
    );
    let tid = send_reply.unwrap()["thread"].as_str().unwrap().to_string();
    fulcrum.grant_use(&tid, "0x1", "once");
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-use-1", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // 1. Capture window 0x1 via the unified `capture` tool (authorized by the live use share).
    let (cap, _, _) = request_with_capture(
        &mut svc,
        80,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let cap_reply = cap.expect("capture reply");
    assert_eq!(cap_reply["ok"], true, "{cap_reply}");
    assert_eq!(
        decode_png_dims(cap_reply["image"]["data"].as_str().unwrap()),
        (1200, 900)
    );

    // 2. Click at (600, 450) in 1200x900 capture pixels -> maps to (400, 300) logical.
    let click = svc.handle_request(
        81,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "click",
            "arguments": { "id": "0x1", "x": 600, "y": 450, "button": "left" }
        }),
        &mut log,
    );
    assert_eq!(click.reply.unwrap()["ok"], true);
    assert!(
        click
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "act" && b.message["kind"] == "input"),
        "click must broadcast an input act"
    );

    // 3. Double click, drag, scroll, type, key, wait (with capture), and zoom.
    for (peer_id, tool, args) in [
        (82, "double_click", json!({ "id": "0x1", "x": 300, "y": 150 })),
        (
            83,
            "drag",
            json!({ "id": "0x1", "from_x": 150, "from_y": 150, "to_x": 450, "to_y": 300 }),
        ),
        (
            84,
            "scroll",
            json!({ "id": "0x1", "x": 600, "y": 450, "dx": 0, "dy": -3 }),
        ),
        (85, "type", json!({ "id": "0x1", "text": "echo crowbar-hands" })),
        (86, "key", json!({ "id": "0x1", "key": "Ctrl+Return" })),
        (87, "wait", json!({ "id": "0x1", "wait_ms": 50, "capture": true })),
        (
            88,
            "zoom",
            json!({ "id": "0x1", "x": 300, "y": 150, "width": 300, "height": 300 }),
        ),
    ] {
        let (reply_opt, _, _) = request_with_capture(
            &mut svc,
            peer_id,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": tool,
                "arguments": args
            }),
            &mut log,
        );
        let reply = reply_opt.unwrap_or_else(|| panic!("tool {tool} missing reply"));
        assert_eq!(reply["ok"], true, "tool {tool} failed: {reply}");
        if tool == "wait" {
            assert_eq!(
                reply["image"]["mime_type"], "image/png",
                "tool {tool} should return a PNG image block: {reply}"
            );
            assert_eq!(decode_png_dims(reply["image"]["data"].as_str().unwrap()), (1200, 900));
        } else if tool == "zoom" {
            assert_eq!(
                reply["image"]["mime_type"], "image/png",
                "tool {tool} should return a PNG image block: {reply}"
            );
            assert_eq!(decode_png_dims(reply["image"]["data"].as_str().unwrap()), (300, 300));
        }
    }

    // Verify mapped logical coordinates sent to Fulcrum (and zero JSON capture ops).
    let reqs = fulcrum.input_requests();
    assert_eq!(reqs.len(), 7, "zoom must capture on Wayland, not JSON: {reqs:?}");
    assert_eq!(reqs[0]["op"], "input_click");
    assert_eq!(reqs[0]["x"], 400);
    assert_eq!(reqs[0]["y"], 300);
    assert_eq!(reqs[0]["count"], 1);

    assert_eq!(reqs[1]["op"], "input_click");
    assert_eq!(reqs[1]["x"], 200);
    assert_eq!(reqs[1]["y"], 100);
    assert_eq!(reqs[1]["count"], 2);

    assert_eq!(reqs[2]["op"], "input_drag");
    assert_eq!(reqs[2]["from_x"], 100);
    assert_eq!(reqs[2]["from_y"], 100);
    assert_eq!(reqs[2]["to_x"], 300);
    assert_eq!(reqs[2]["to_y"], 200);

    assert_eq!(reqs[3]["op"], "input_scroll");
    assert_eq!(reqs[3]["x"], 400);
    assert_eq!(reqs[3]["y"], 300);
    assert_eq!(reqs[3]["dy"], -3);

    assert_eq!(reqs[4]["op"], "input_text");
    assert_eq!(reqs[4]["text"], "echo crowbar-hands");

    assert_eq!(reqs[5]["op"], "input_key");
    assert_eq!(reqs[5]["key"], "Ctrl+Return");

    assert_eq!(reqs[6]["op"], "input_wait");
    assert_eq!(reqs[6]["wait_ms"], 50);
    assert!(
        reqs[6].get("capture").is_none(),
        "input_wait must not send capture on JSON socket: {:?}",
        reqs[6]
    );

    // 4. Refusal codes become clear, actionable tool errors.
    for (peer_id, code, expected_substr) in [
        (89, "in_use", "Another thread"),
        (90, "not_visible", "cannot be targeted right now"),
        (91, "not_found", "no longer open"),
        (94, "invalid_request", "invalid input"),
    ] {
        fulcrum.force_next_input_error(code, "forced");
        let err_out = svc.handle_request(
            peer_id,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": "click",
                "arguments": { "id": "0x1", "x": 100, "y": 100 }
            }),
            &mut log,
        );
        let reply = err_out.reply.unwrap();
        assert_eq!(reply["ok"], false, "code {code} must return error: {reply}");
        let msg = reply["text"].as_str().unwrap_or("");
        assert!(
            msg.to_lowercase().contains(&expected_substr.to_lowercase()),
            "code {code} error should mention {expected_substr:?}, got {msg:?}"
        );
    }

    // 5. Locked desktop returns clear locked error without pausing for a share card.
    fulcrum.set_locked(true);
    let locked_out = svc.handle_request(
        95,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "type",
            "arguments": { "id": "0x1", "text": "blocked" }
        }),
        &mut log,
    );
    let locked_reply = locked_out.reply.unwrap();
    assert_eq!(locked_reply["ok"], false);
    assert!(
        locked_reply["text"].as_str().unwrap_or("").contains("locked"),
        "{locked_reply}"
    );
    fulcrum.set_locked(false);

    // 6. Pointer op on an uncached window (`0x2`) refuses cleanly asking for capture first;
    //    out-of-bounds coordinates on cached `0x1` refuse cleanly instead of clamping;
    //    heavily-escaped text exceeding Fulcrum's 4096-byte frame refuses cleanly;
    //    invalid-arg input call records a failed input act in the work list.
    let uncached = svc.handle_request(
        196,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "click",
            "arguments": { "id": "0x2", "x": 50, "y": 50 }
        }),
        &mut log,
    );
    let uncached_reply = uncached.reply.unwrap();
    assert_eq!(uncached_reply["ok"], false);
    assert!(
        uncached_reply["text"].as_str().unwrap_or("").contains("capture"),
        "uncached click should instruct caller to capture first: {uncached_reply}"
    );

    let oob = svc.handle_request(
        197,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "click",
            "arguments": { "id": "0x1", "x": 9999, "y": -5 }
        }),
        &mut log,
    );
    let oob_reply = oob.reply.unwrap();
    assert_eq!(oob_reply["ok"], false);
    assert!(
        oob_reply["text"].as_str().unwrap_or("").contains("outside"),
        "out-of-bounds click must be rejected instead of clamped: {oob_reply}"
    );

    let escaped_huge = svc.handle_request(
        198,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "type",
            "arguments": { "id": "0x1", "text": "\"".repeat(2000) }
        }),
        &mut log,
    );
    let escaped_reply = escaped_huge.reply.unwrap();
    assert_eq!(escaped_reply["ok"], false);
    assert!(
        escaped_reply["text"].as_str().unwrap_or("").contains("JSON escaping"),
        "heavily-escaped text must be rejected before Fulcrum frame overflow: {escaped_reply}"
    );

    let bad_args = svc.handle_request(
        199,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "key",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    assert_eq!(bad_args.reply.unwrap()["ok"], false);
    assert!(
        bad_args
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "act" && b.message["kind"] == "input" && b.message["state"] == "failed"),
        "invalid-arg input call must record a failed input act"
    );

    // Queuing a message with a turn-scoped `once` use share while a turn is working
    // (when steering is already occupied so the new message would queue for a later turn)
    // must be refused cleanly so it cannot leak into the current turn or disappear.
    let _steer = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "steer in flight" }),
        &mut log,
    );
    let steer_id = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("steer call");
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id,
        taken: Err("busy".into()),
    });
    let queued_eff = svc.on_harness_readable(&mut log);
    let queued_id = queued_eff
        .replies
        .iter()
        .find(|r| r.message["reply"] == "queued")
        .and_then(|r| r.message["queued"].as_str())
        .expect("queued message id")
        .to_string();
    let bad_queue_use = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send",
            "thread": tid,
            "text": "next turn with use",
            "shares": [{ "kind": "use_window", "target": "0x2", "scope": "once" }]
        }),
        &mut log,
    );
    assert_eq!(bad_queue_use.reply.as_ref().unwrap()["reply"], "error");
    assert_eq!(bad_queue_use.reply.as_ref().unwrap()["code"], "working");
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "unqueue", "thread": tid, "id": queued_id }),
        &mut log,
    );

    // Capture `0x2` (read-only share) so its capture coords are cached, then calling `click`
    // pauses on a `use_window` share card, and answering `"once"` replays the click.
    fulcrum.set_window_capture(
        "0x2",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x2",
            "app_id": "editor",
            "title": "notes.txt",
            "width": 1200,
            "height": 900,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 180,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": png_base64
        }),
    );
    fulcrum.grant_visual(&tid, "window", "0x2", "allowance");
    let (cap2, _, _) = request_with_capture(
        &mut svc,
        200,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture",
            "arguments": { "id": "0x2" }
        }),
        &mut log,
    );
    assert_eq!(cap2.unwrap()["ok"], true);

    let paused = svc.handle_request(
        96,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "click",
            "arguments": { "id": "0x2", "x": 150, "y": 150 }
        }),
        &mut log,
    );
    assert!(
        paused.reply.is_none(),
        "unshared click must pause for inline share card"
    );
    let share_req = paused
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("share-request broadcast");
    assert_eq!(share_req.message["kind"], "use_window");
    assert_eq!(share_req.message["target"], "0x2");
    let req_id = share_req.message["request"].as_str().unwrap().to_string();

    // Shell grants use in Fulcrum and sends answer-share "once".
    fulcrum.grant_use(&tid, "0x2", "once");
    let answered = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "answer-share",
            "thread": tid,
            "request": req_id,
            "answer": "once"
        }),
        &mut log,
    );
    assert_eq!(answered.reply.unwrap()["reply"], "ok");
    let deferred_yes = svc.take_peer_replies();
    let resumed_click = deferred_yes
        .iter()
        .find(|p| p.peer_id == 96)
        .expect("replayed click reply to MCP peer 96");
    assert_eq!(resumed_click.message["ok"], true, "{:?}", resumed_click.message);

    // If the person grants `"allowance"` on a share card and the replayed act itself fails
    // (e.g. `in_use`), Lever must still reply `ok` and mark the card `answered` so the shell
    // does NOT revoke the Allowance the person just granted.
    let paused_allow_err = svc.handle_request(
        201,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "type",
            "arguments": { "id": "0x4", "text": "retry me" }
        }),
        &mut log,
    );
    assert!(paused_allow_err.reply.is_none());
    let req_id_allow_err = paused_allow_err
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .unwrap()
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();
    fulcrum.grant_use(&tid, "0x4", "allowance");
    fulcrum.force_next_input_error("in_use", "another thread is currently using this window");
    let answered_allow_err = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "answer-share",
            "thread": tid,
            "request": req_id_allow_err,
            "answer": "allowance"
        }),
        &mut log,
    );
    assert_eq!(
        answered_allow_err.reply.unwrap()["reply"],
        "ok",
        "post-grant act error must still reply ok so the shell preserves the new Allowance"
    );
    assert!(
        answered_allow_err
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "answered"),
        "post-grant act error must mark share card answered"
    );
    let deferred_allow_err = svc.take_peer_replies();
    let failed_replay = deferred_allow_err
        .iter()
        .find(|p| p.peer_id == 201)
        .expect("replayed failure reply to MCP peer 201");
    assert_eq!(failed_replay.message["ok"], false);
    assert!(
        failed_replay.message["text"]
            .as_str()
            .unwrap_or("")
            .contains("Another thread"),
        "{:?}",
        failed_replay.message
    );

    // Answering "no" on another unshared window returns a clear refusal error.
    let paused_no = svc.handle_request(
        97,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "type",
            "arguments": { "id": "0x3", "text": "nope" }
        }),
        &mut log,
    );
    assert!(paused_no.reply.is_none());
    let req_id_no = paused_no
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .unwrap()
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();
    let answered_no = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id_no, "answer": "no" }),
        &mut log,
    );
    assert_eq!(answered_no.reply.unwrap()["reply"], "ok");
    let deferred_no = svc.take_peer_replies();
    let declined_reply = deferred_no
        .iter()
        .find(|p| p.peer_id == 97)
        .expect("declined reply to peer 97");
    assert_eq!(declined_reply.message["ok"], false);
    assert!(
        declined_reply.message["text"]
            .as_str()
            .unwrap_or("")
            .contains("chose not to share"),
        "{:?}",
        declined_reply.message
    );

    // Duplicate ACP ToolCall + ToolCallUpdate echoed by the harness for an input
    // tool must be suppressed so the work list does not show duplicate rows.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-dup-type".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_type".into()),
        state: Some("working".into()),
        detail: None,
    });
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-dup-type".into(),
        is_new: false,
        kind: None,
        title: None,
        state: Some("done".into()),
        detail: Some("Typed 18 characters.".into()),
    });
    let dup_eff = svc.on_harness_readable(&mut log);
    let dup_msgs: Vec<_> = dup_eff.broadcasts.iter().map(|b| &b.message).collect();
    assert!(
        !dup_msgs.iter().any(|m| m["event"] == "act"),
        "duplicate harness ToolCall for crowbar_type must be suppressed: {dup_msgs:?}"
    );

    // 7. Ending the turn notifies Fulcrum via `end_turn` (so turn-scoped `once` use shares end).
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    assert!(
        fulcrum.ended_turns().contains(&tid),
        "ending a turn must call Fulcrum end_turn for {tid}, got {:?}",
        fulcrum.ended_turns()
    );

    // 8. SQLite thread record preserves every input act AND the exact typed text.
    let resumed = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let acts = resumed["turns"][0]["acts"].as_array().expect("recorded acts");
    assert!(
        acts.iter().any(|a| {
            a["kind"] == "input" && a["detail"].as_str().is_some_and(|d| d.contains("echo crowbar-hands"))
        }),
        "recorded acts must include the exact typed text: {acts:?}"
    );
    assert!(
        acts.iter()
            .any(|a| a["kind"] == "input" && a["title"].as_str().unwrap_or("").contains("Clicked foot")),
        "recorded acts must include click act: {acts:?}"
    );
    // Ensure no raw PNG base64 leaked into any recorded act detail.
    for act in acts {
        if let Some(d) = act["detail"].as_str() {
            assert!(!d.contains(png_base64), "raw PNG base64 leaked into act detail: {d}");
        }
    }

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn in_process_stepped_in_and_stopped_tool_errors_and_stop_all_preserves_allowances() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let png_base64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "foot",
            "title": "shell",
            "width": 800,
            "height": 600,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": png_base64
        }),
    );

    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Start thread 1 with a use_window allowance on 0x1.
    let send1 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "work in foot" }),
        &mut log,
    );
    let tid1 = send1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    fulcrum.grant_use(&tid1, "0x1", "allowance");
    drive_init_and_session(&mut svc, &handle, &mut log, &tid1, "ses-stop-1", "ask-first");
    let (auth, tok1) = mcp_credentials(&handle, &tid1);

    // 1. When Fulcrum refuses with `stepped_in`, Lever surfaces a tool error telling
    //    the Agent the person stepped in and to look again (and emits no share card).
    fulcrum.force_next_input_error("stepped_in", "the person stepped in to this window");
    let stepped = svc.handle_request(
        90,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "type",
            "arguments": { "id": "0x1", "text": "ls\n" }
        }),
        &mut log,
    );
    let stepped_reply = stepped.reply.expect("immediate error reply on stepped_in");
    assert_eq!(stepped_reply["ok"], false);
    let stepped_text = stepped_reply["text"].as_str().unwrap_or("").to_lowercase();
    assert!(
        stepped_text.contains("stepped in") && stepped_text.contains("look again"),
        "stepped_in tool error must tell Agent person stepped in and to look again: {stepped_reply}"
    );
    assert!(
        !stepped.broadcasts.iter().any(|b| b.message["event"] == "share-request"),
        "stepped_in must not raise a share card"
    );

    // 2. When Fulcrum refuses with `stopped`, Lever surfaces a clear stopped tool error.
    fulcrum.force_next_input_error("stopped", "the person stopped the Agent's hands");
    let stopped_tool = svc.handle_request(
        91,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "key",
            "arguments": { "id": "0x1", "key": "Return" }
        }),
        &mut log,
    );
    let stopped_reply = stopped_tool.reply.expect("immediate error reply on stopped");
    assert_eq!(stopped_reply["ok"], false);
    let stopped_text = stopped_reply["text"].as_str().unwrap_or("").to_lowercase();
    assert!(
        stopped_text.contains("stopped"),
        "stopped tool error must explain the person stopped the Agent's hands: {stopped_reply}"
    );

    // 3. Start a second concurrent working thread, then issue `stop-all`:
    //    both threads' active sessions receive cancel_session, no allowance is revoked,
    //    and once cancelled, the next message on tid1 continues using 0x1 without re-sharing.
    let send2 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "second concurrent task" }),
        &mut log,
    );
    let tid2 = send2.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid2, "ses-stop-2", "ask-first");

    let stop_all = svc.handle_request(1, false, false, &json!({ "op": "stop-all" }), &mut log);
    let stop_reply = stop_all.reply.expect("stop-all reply");
    assert_eq!(stop_reply["reply"], "ok", "{stop_reply}");
    let calls = handle.calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "ses-stop-1"))
            && calls
                .iter()
                .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "ses-stop-2")),
        "stop-all must cancel every working thread's harness session, got {calls:?}"
    );

    // Finish both cancelled prompts.
    handle.push_events([
        HarnessEvent::PromptFinished {
            thread_id: tid1.clone(),
            turn: 1,
            outcome: TurnOutcome::Stopped,
        },
        HarnessEvent::PromptFinished {
            thread_id: tid2.clone(),
            turn: 1,
            outcome: TurnOutcome::Stopped,
        },
    ]);
    let _ = svc.on_harness_readable(&mut log);

    assert!(
        fulcrum.revoked_threads().is_empty(),
        "stop-all must never revoke thread allowances: {:?}",
        fulcrum.revoked_threads()
    );

    // Send the person's next message on tid1 without re-sharing: allowance stays intact and works.
    let next_send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid1, "text": "carry on in foot" }),
        &mut log,
    );
    assert_eq!(next_send.reply.unwrap()["reply"], "sent");
    let (_, tok1_next) = mcp_credentials(&handle, &tid1);
    let next_type = svc.handle_request(
        92,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1_next,
            "tool": "type",
            "arguments": { "id": "0x1", "text": "pwd\n" }
        }),
        &mut log,
    );
    assert_eq!(
        next_type.reply.unwrap()["ok"],
        true,
        "allowance must remain intact after stop-all so the next message carries on"
    );

    // Reading the Agent's own isolated clipboard and primary selection via source="agent"
    // forwards source="agent" to Fulcrum without requiring a Clipboard Share card, while
    // invalid sources are rejected and default (person) reads still pause for a Share card.
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "AGENT_FOOT_COPIED_OUTPUT",
        "bytes": 24,
        "truncated": false
    }));
    fulcrum.set_selection(json!({
        "reply": "selection",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "AGENT_FOOT_SELECTED_OUTPUT",
        "bytes": 26,
        "truncated": false
    }));
    let agent_clip = svc.handle_request(
        93,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1_next,
            "tool": "read_clipboard",
            "arguments": { "source": "agent" }
        }),
        &mut log,
    );
    let agent_clip_reply = agent_clip.reply.expect("source=agent clipboard must reply immediately");
    assert_eq!(agent_clip_reply["ok"], true, "{agent_clip_reply}");
    assert!(
        agent_clip_reply["text"]
            .as_str()
            .unwrap()
            .contains("AGENT_FOOT_COPIED_OUTPUT"),
        "{agent_clip_reply}"
    );
    let agent_sel = svc.handle_request(
        94,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1_next,
            "tool": "read_selection",
            "arguments": { "source": "agent" }
        }),
        &mut log,
    );
    let agent_sel_reply = agent_sel.reply.expect("source=agent selection must reply immediately");
    assert_eq!(agent_sel_reply["ok"], true, "{agent_sel_reply}");
    assert!(
        agent_sel_reply["text"]
            .as_str()
            .unwrap()
            .contains("AGENT_FOOT_SELECTED_OUTPUT"),
        "{agent_sel_reply}"
    );
    let bad_src = svc.handle_request(
        95,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1_next,
            "tool": "read_clipboard",
            "arguments": { "source": "invalid" }
        }),
        &mut log,
    );
    assert_eq!(bad_src.reply.unwrap()["ok"], false);
    let person_clip_paused = svc.handle_request(
        96,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1_next,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(
        person_clip_paused.reply.is_none(),
        "default (person) read_clipboard without Clipboard Share must still pause for Share card"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn agent_clipboard_read_falls_back_to_the_pending_alias_its_input_used() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "foot",
            "title": "shell",
            "width": 800,
            "height": 600,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="
        }),
    );
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // A new thread's use share is still bound under its pending alias, so the
    // Agent's own clipboard and selection live under that alias in Fulcrum.
    fulcrum.grant_use("pending:clip-1", "0x1", "once");
    let (send_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "copy the output in foot",
            "shares": [{ "kind": "use_window", "scope": "once", "target": "0x1", "share_thread": "pending:clip-1" }]
        }),
        &mut log,
    );
    let reply = send_reply.unwrap();
    let tid = reply["thread"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"))
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-clip-1", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    fulcrum.set_agent_clipboard_thread("pending:clip-1");
    fulcrum.set_clipboard(json!({
        "reply": "clipboard",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "COPIED_UNDER_ALIAS",
        "bytes": 18,
        "truncated": false
    }));
    fulcrum.set_selection(json!({
        "reply": "selection",
        "empty": false,
        "mime": "text/plain;charset=utf-8",
        "text": "SELECTED_UNDER_ALIAS",
        "bytes": 20,
        "truncated": false
    }));

    for (id, tool, expected) in [
        (70, "read_clipboard", "COPIED_UNDER_ALIAS"),
        (71, "read_selection", "SELECTED_UNDER_ALIAS"),
    ] {
        let out = svc.handle_request(
            id,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": tool,
                "arguments": { "source": "agent" }
            }),
            &mut log,
        );
        let reply = out.reply.expect("source=agent read must reply immediately");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(
            reply["text"].as_str().unwrap_or("").contains(expected),
            "{tool} with source=agent must fall back to the pending alias: {reply}"
        );
    }
    let calls = fulcrum.state.lock().unwrap().read_calls.clone();
    assert!(
        calls.contains(&("read_clipboard:agent".to_string(), "pending:clip-1".to_string()))
            && calls.contains(&("read_selection:agent".to_string(), "pending:clip-1".to_string())),
        "{calls:?}"
    );
}

#[test]
fn permission_withdrawal_scopes_to_withdrawing_thread_when_handles_collide() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let t1 = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "one" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &t1, "s-1", "ask-first");

    let t2 = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "two" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &t2, "s-2", "ask-first");

    // Both separate thread harnesses issue handle = 1.
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: t1.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 1,
        harness_call_id: "call-1".into(),
        kind: Some("command".into()),
        title: "echo one".into(),
        detail: Some("echo one".into()),
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: t2.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 1,
        harness_call_id: "call-2".into(),
        kind: Some("command".into()),
        title: "echo two".into(),
        detail: Some("echo two".into()),
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    svc.on_harness_readable(&mut log);

    // Thread 2's harness withdraws handle 1: only thread 2's request is withdrawn.
    handle.push_event(HarnessEvent::PermissionWithdrawn { handle: 1 });
    let effects = svc.on_harness_readable_for(&crowbar_lever::service::HarnessKey::Thread(t2.clone()), &mut log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|b| b.thread_id == t2 && b.message["event"] == "request" && b.message["state"] == "withdrawn"),
        "expected thread 2's request to be withdrawn"
    );
    assert!(
        !effects
            .broadcasts
            .iter()
            .any(|b| b.thread_id == t1 && b.message["state"] == "withdrawn"),
        "thread 1's request must not be withdrawn by thread 2"
    );

    let r1 = svc
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": t1 }), &mut log)
        .reply
        .unwrap();
    let r2 = svc
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": t2 }), &mut log)
        .reply
        .unwrap();
    assert_eq!(r1["turns"][0]["requests"][0]["state"], "waiting", "{r1}");
    assert_eq!(r2["turns"][0]["requests"][0]["state"], "withdrawn", "{r2}");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn exited_harness_with_open_stdout_kills_tree_even_when_stale_and_drains_queue_to_fresh_harness() {
    // Part A: `env_stale` is set while a turn is active, then the harness exits
    // with a final PromptFinished still buffered and stdout held open by a child.
    // `on_wake` must still kill the dead harness's tree rather than letting
    // `reap_stale_and_idle_harnesses` gently `stop()` it.
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "work" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-stale", "ask-first");
    let _ = handle.take_calls();

    // Toggle free-models while busy so the slot becomes `env_stale`.
    let _ = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "free-models", "enabled": true }),
        &mut log,
    );

    // Buffered PromptFinished arrives as the harness process itself exits
    // (without EOF on stdout because a child still holds the pipe open).
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    handle.mark_exited(&tid);
    let _ = svc.on_wake(&mut log);

    let calls = handle.take_calls();
    assert!(
        calls.contains(&RecordedCall::KilledTree),
        "exited stale harness must be torn down with kill_tree, not stop: {calls:?}"
    );
    assert!(
        !calls.contains(&RecordedCall::Stopped),
        "exited stale harness must not take the graceful stop path: {calls:?}"
    );
    svc.shutdown(&mut log).unwrap();

    // Part B: A queued follow-up waits behind turn 1 when the harness finishes
    // turn 1 and exits with stdout still open. `on_wake` must tear down the dead
    // harness first and drain the queued follow-up onto a fresh harness process
    // instead of dispatching it onto the dead one.
    let dir2 = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc2, handle2, mut log2, _) = build_service(&dir2, caps, None);
    let tid2 = svc2
        .handle_request(1, true, false, &json!({ "op": "send", "text": "turn 1" }), &mut log2)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc2, &handle2, &mut log2, &tid2, "s-q1", "ask-first");
    let q_reply = svc2
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid2, "text": "queued turn 2" }),
            &mut log2,
        )
        .reply
        .unwrap();
    assert_eq!(q_reply["reply"], "queued");
    assert_eq!(handle2.spawns(), 1);
    let _ = handle2.take_calls();

    handle2.push_event(HarnessEvent::PromptFinished {
        thread_id: tid2.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    handle2.mark_exited(&tid2);
    let _ = svc2.on_wake(&mut log2);

    let calls2 = handle2.take_calls();
    assert!(calls2.contains(&RecordedCall::KilledTree), "{calls2:?}");
    assert_eq!(
        handle2.spawns(),
        2,
        "queued follow-up must spawn a fresh harness instead of dispatching to the dead one"
    );
    let rec = svc2
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": tid2 }), &mut log2)
        .reply
        .unwrap();
    assert_eq!(rec["turns"].as_array().unwrap().len(), 2, "{rec}");
    assert_eq!(rec["turns"][0]["state"], "done", "{rec}");
    assert_eq!(rec["turns"][1]["state"], "working", "{rec}");
    svc2.shutdown(&mut log2).unwrap();

    // Part C: Same scenario driven through `on_harness_readable_for` directly
    // (matching the live `poll()` path when stdout POLLIN and SIGCHLD arrive in
    // the same poll cycle): `env_stale` must still take `KilledTree`, and a
    // queued follow-up must spawn a fresh harness rather than targeting the
    // dead one.
    let dir3 = TempDir::new();
    let mut caps3 = full_capabilities();
    caps3.supports_steering = false;
    let (mut svc3, handle3, mut log3, _) = build_service(&dir3, caps3, None);
    let tid3 = svc3
        .handle_request(1, true, false, &json!({ "op": "send", "text": "turn 1" }), &mut log3)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc3, &handle3, &mut log3, &tid3, "s-poll", "ask-first");
    let _ = svc3.handle_request(
        1,
        true,
        false,
        &json!({ "op": "free-models", "enabled": true }),
        &mut log3,
    );
    let q3 = svc3
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid3, "text": "queued via readable" }),
            &mut log3,
        )
        .reply
        .unwrap();
    assert_eq!(q3["reply"], "queued");
    assert_eq!(handle3.spawns(), 1);
    let _ = handle3.take_calls();

    handle3.push_event(HarnessEvent::PromptFinished {
        thread_id: tid3.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    handle3.mark_exited(&tid3);
    let _ = svc3.on_harness_readable_for(&crowbar_lever::service::HarnessKey::Thread(tid3.clone()), &mut log3);

    let calls3 = handle3.take_calls();
    assert!(
        calls3.contains(&RecordedCall::KilledTree),
        "on_harness_readable_for must tear down an exited harness with kill_tree: {calls3:?}"
    );
    assert!(
        !calls3.contains(&RecordedCall::Stopped),
        "on_harness_readable_for must not gracefully stop an exited stale harness: {calls3:?}"
    );
    assert_eq!(
        handle3.spawns(),
        2,
        "queued follow-up drained by on_harness_readable_for must spawn a fresh harness"
    );
    let rec3 = svc3
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": tid3 }), &mut log3)
        .reply
        .unwrap();
    assert_eq!(rec3["turns"].as_array().unwrap().len(), 2, "{rec3}");
    assert_eq!(rec3["turns"][0]["state"], "done", "{rec3}");
    assert_eq!(rec3["turns"][1]["state"], "working", "{rec3}");
    svc3.shutdown(&mut log3).unwrap();
}

#[test]
fn archiving_a_thread_with_in_flight_steer_drops_it_instead_of_queueing() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "work" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-steer-arch", "ask-first");
    let _ = handle.take_calls();

    // Send a steer while turn 1 is in flight (leaves a `'steering'` row + pending_steer).
    let steer_out = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "mid-turn steer" }),
        &mut log,
    );
    assert!(steer_out.reply.is_none(), "steer waits for harness reply");

    // Archiving must drop the in-flight steer instead of converting it to `queued`.
    let arch = svc.handle_request(1, true, false, &json!({ "op": "archive", "thread": tid }), &mut log);
    assert_eq!(arch.reply.unwrap()["reply"], "archived");
    assert!(
        arch.broadcasts
            .iter()
            .any(|b| b.thread_id == tid && b.message["event"] == "queued" && b.message["state"] == "dropped"),
        "expected dropped event for in-flight steer on archive"
    );
    assert!(
        !arch
            .broadcasts
            .iter()
            .any(|b| b.thread_id == tid && b.message["event"] == "queued" && b.message["state"] == "queued"),
        "archived thread must not emit a queued event for an in-flight steer"
    );
    let check_store = Store::open(&db_path, unix_now()).unwrap();
    assert!(
        check_store.queued_of(&tid, false).unwrap().is_empty(),
        "no active queued message may remain after archiving"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn on_demand_mcp_list_tools_refresh_marks_running_harness_stale() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let bin = dir.0.join("crowbar");
    let write_bin = |actions_json: &str| {
        let tmp = bin.with_extension("tmp");
        let body = format!("#!/bin/sh\necho '{actions_json}'\n");
        std::fs::write(&tmp, body).unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&tmp, &bin).unwrap();
    };
    write_bin(
        r#"{"schema_version":1,"actions":[{"thing":"appearance","act":"get","summary":"Read","description":"Read","mutates":false,"needs_root":false,"input_schema":{"type":"object","properties":{}}}]}"#,
    );

    let (mut svc, handle, mut log, _db) = build_service(&dir, full_capabilities(), None);
    svc.set_crowbar_bin_for_test(bin.clone());

    let send = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-act-1", "ask-first");
    let (auth, _session_tok) = mcp_credentials(&handle, &tid);

    // Finish the turn so the harness is idle (still alive).
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let _ = svc.on_harness_readable(&mut log);
    assert_eq!(handle.spawns(), 1);

    // Replace the crowbar binary with a new action, and hit `mcp-list-tools`
    // BEFORE `on_actions_changed()` drains inotify.
    write_bin(
        r#"{"schema_version":1,"actions":[{"thing":"appearance","act":"get","summary":"Read","description":"Read","mutates":false,"needs_root":false,"input_schema":{"type":"object","properties":{}}},{"thing":"appearance","act":"set","summary":"Set","description":"Set","mutates":true,"needs_root":false,"input_schema":{"type":"object","properties":{}}}]}"#,
    );
    let list_out = svc.handle_request(
        2,
        false,
        true,
        &json!({ "op": "mcp-list-tools", "auth": auth }),
        &mut log,
    );
    let tools = list_out.reply.unwrap()["tools"].as_array().unwrap().len();
    assert_eq!(tools, 2);

    // Because `mcp-list-tools` refreshed a changed catalog while a harness was
    // running, `on_wake` must recycle the idle harness so the next turn spawns
    // a fresh harness with updated permissions.
    let _ = svc.on_wake(&mut log);
    let _ = svc.handle_request(
        3,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "after reload" }),
        &mut log,
    );
    assert_eq!(
        handle.spawns(),
        2,
        "on-demand refresh in mcp-list-tools must mark running harness stale and trigger respawn"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn spawning_another_thread_harness_after_crowbar_change_marks_existing_harness_stale() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let bin = dir.0.join("crowbar");
    let write_bin = |actions_json: &str| {
        let tmp = bin.with_extension("tmp");
        let body = format!("#!/bin/sh\necho '{actions_json}'\n");
        std::fs::write(&tmp, body).unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&tmp, &bin).unwrap();
    };
    write_bin(
        r#"{"schema_version":1,"actions":[{"thing":"appearance","act":"get","summary":"Read","description":"Read","mutates":false,"needs_root":false,"input_schema":{"type":"object","properties":{}}}]}"#,
    );

    let (mut svc, handle, mut log, _db) = build_service(&dir, full_capabilities(), None);
    svc.set_crowbar_bin_for_test(bin.clone());

    // Thread 1 starts a harness and finishes its turn (now idle).
    let t1 = svc
        .handle_request(1, false, false, &json!({ "op": "send", "text": "hello t1" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &t1, "ses-t1", "ask-first");
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: t1.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let _ = svc.on_harness_readable(&mut log);
    assert_eq!(handle.spawns(), 1);

    // Replace `crowbar` on disk, then start thread 2's harness BEFORE `on_actions_changed()` runs.
    write_bin(
        r#"{"schema_version":1,"actions":[{"thing":"appearance","act":"get","summary":"Read","description":"Read","mutates":false,"needs_root":false,"input_schema":{"type":"object","properties":{}}},{"thing":"appearance","act":"set","summary":"Set","description":"Set","mutates":true,"needs_root":false,"input_schema":{"type":"object","properties":{}}}]}"#,
    );
    let _t2 = svc
        .handle_request(2, false, false, &json!({ "op": "send", "text": "hello t2" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(handle.spawns(), 2);

    // `ensure_harness` refreshed the catalog for thread 2 and must have marked
    // thread 1's existing harness stale so `on_wake` recycles it and a follow-up
    // turn on thread 1 spawns a fresh harness with updated permissions.
    let _ = svc.on_wake(&mut log);
    let _ = svc.handle_request(
        3,
        false,
        false,
        &json!({ "op": "send", "thread": t1, "text": "after reload t1" }),
        &mut log,
    );
    assert_eq!(
        handle.spawns(),
        3,
        "refresh during another thread's harness spawn must mark existing harnesses stale"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn shared_window_capture_and_input_continue_after_workspace_switch_until_lock() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "foot",
            "title": "shell",
            "width": 1200,
            "height": 900,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 180,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="
        }),
    );
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "keep working in foot while I switch workspace" }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-ws-532", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_use(&tid, "0x1", "allowance");

    // Capture on workspace 1 first so coordinate mapping learns the window's scale.
    let (cap1_opt, _, _) = request_with_capture(
        &mut svc,
        10,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let cap1 = cap1_opt.unwrap();
    assert_eq!(cap1["ok"], true, "{cap1}");

    // Person switches to workspace 2 while window 0x1 stays on workspace 1.
    fulcrum.set_snapshot(json!({
        "reply": "snapshot",
        "workspace": 2,
        "active": "0x2",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            {
                "id": "0x1",
                "app_id": "foot",
                "title": "shell",
                "workspace": 1,
                "display": "DP-1",
                "mode": "floating",
                "rect": { "x": 48, "y": 48, "width": 800, "height": 600 },
                "attention": false
            },
            {
                "id": "0x2",
                "app_id": "com.crowbaros.Editor",
                "title": "notes.md",
                "workspace": 2,
                "display": "DP-1",
                "mode": "floating",
                "rect": { "x": 80, "y": 80, "width": 900, "height": 640 },
                "attention": false
            }
        ],
        "displays": [{ "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 180 }]
    }));

    // desktop_context sees workspace 2, while capture_window and input tools still succeed on 0x1.
    let ctx = svc
        .handle_request(
            11,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": "desktop_context",
                "arguments": {}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(ctx["ok"], true, "{ctx}");
    assert!(ctx["text"].as_str().unwrap_or("").contains(r#""workspace":2"#), "{ctx}");

    for (peer_id, tool, args) in [
        (12, "capture_window", json!({ "id": "0x1" })),
        (13, "click", json!({ "id": "0x1", "x": 300, "y": 150 })),
        (14, "type", json!({ "id": "0x1", "text": "cargo test" })),
        (15, "wait", json!({ "id": "0x1", "wait_ms": 50, "capture": true })),
    ] {
        let (reply_opt, _, _) = request_with_capture(
            &mut svc,
            peer_id,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": tool,
                "arguments": args
            }),
            &mut log,
        );
        let reply = reply_opt.unwrap();
        assert_eq!(
            reply["ok"], true,
            "tool {tool} must succeed across workspace switch: {reply}"
        );
    }

    let reads = fulcrum.state.lock().unwrap().read_calls.clone();
    let cap_reads = reads
        .iter()
        .filter(|(op, target)| op == "capture_window" && target == &format!("{tid}:0x1"))
        .count();
    assert_eq!(
        cap_reads, 3,
        "Fulcrum must have received pre-switch, off-workspace capture_window, and post-wait Wayland captures: {reads:?}"
    );
    let input_reqs = fulcrum.input_requests();
    assert!(
        input_reqs
            .iter()
            .any(|r| r["op"] == "input_click" && r["id"] == "0x1" && r["thread"] == tid),
        "Fulcrum must have received off-workspace input_click: {input_reqs:?}"
    );
    assert!(
        input_reqs
            .iter()
            .any(|r| r["op"] == "input_text" && r["id"] == "0x1" && r["text"] == "cargo test"),
        "Fulcrum must have received off-workspace input_text: {input_reqs:?}"
    );
    assert!(
        input_reqs
            .iter()
            .any(|r| r["op"] == "input_wait" && r["id"] == "0x1" && r["wait_ms"] == 50 && r.get("capture").is_none()),
        "Fulcrum must have received off-workspace input_wait (without JSON capture): {input_reqs:?}"
    );

    // Locking the desktop still refuses both capture and input on the hidden shared window.
    fulcrum.set_locked(true);
    for (peer_id, tool, args) in [
        (16, "capture_window", json!({ "id": "0x1" })),
        (17, "click", json!({ "id": "0x1", "x": 300, "y": 150 })),
        (18, "type", json!({ "id": "0x1", "text": "blocked" })),
    ] {
        let (reply_opt, _, _) = request_with_capture(
            &mut svc,
            peer_id,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": tool,
                "arguments": args
            }),
            &mut log,
        );
        let reply = reply_opt.unwrap();
        assert_eq!(reply["ok"], false, "locked must refuse {tool}: {reply}");
        assert!(
            reply["text"].as_str().unwrap_or("").to_lowercase().contains("locked"),
            "locked refusal for {tool} must mention locked: {reply}"
        );
    }
}

#[test]
fn a_window_the_thread_opened_is_captured_and_used_with_no_share_card_even_while_locked() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let capture = |id: &str, title: &str| {
        json!({
            "reply": "capture",
            "kind": "window",
            "id": id,
            "app_id": "foot",
            "title": title,
            "width": 800,
            "height": 600,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="
        })
    };
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "build it in a terminal of your own" }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-own-533", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // 0x7 is a window this thread's program opened, in its Agent's workspace;
    // 0x1 is the person's, and nothing is shared.
    fulcrum.set_snapshot(json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x1",
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            {
                "id": "0x1", "app_id": "foot", "title": "person", "workspace": 1, "display": "DP-1",
                "mode": "floating", "rect": { "x": 48, "y": 48, "width": 800, "height": 600 }, "attention": false
            },
            {
                "id": "0x7", "app_id": "foot", "title": "agent build", "workspace": 0, "display": "DP-1",
                "mode": "floating", "rect": { "x": 100, "y": 100, "width": 800, "height": 600 }, "attention": false
            }
        ],
        "displays": [{ "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }]
    }));
    fulcrum.set_window_capture("0x1", capture("0x1", "person"));
    fulcrum.set_window_capture("0x7", capture("0x7", "agent build"));
    fulcrum.set_owner("0x7", &tid);

    let call = |svc: &mut Service, log: &mut Log, peer: u64, tool: &str, args: serde_json::Value| {
        let (reply, broadcasts, _) = request_with_capture(
            svc,
            peer,
            false,
            true,
            &json!({ "op": "mcp-call", "auth": auth, "session": session_tok, "tool": tool, "arguments": args }),
            log,
        );
        let card = broadcasts.iter().any(|b| b.message["event"] == "share-request");
        (reply, card)
    };

    // The desktop context marks the thread's own window as its own.
    let (ctx, _) = call(&mut svc, &mut log, 10, "desktop_context", json!({}));
    let ctx = ctx.unwrap();
    let text = ctx["text"].as_str().unwrap();
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    let own = parsed["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == "0x7")
        .unwrap();
    assert_eq!(own["thread"], tid.as_str(), "{text}");
    assert_eq!(own["yours"], true, "{text}");
    assert_eq!(own["workspace"], 0, "{text}");
    let person = parsed["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == "0x1")
        .unwrap();
    assert_eq!(person["yours"], false, "{text}");

    for locked in [false, true] {
        fulcrum.set_locked(locked);
        for (peer, tool, args) in [
            (20, "capture_window", json!({ "id": "0x7" })),
            (21, "click", json!({ "id": "0x7", "x": 30, "y": 40 })),
            (22, "type", json!({ "id": "0x7", "text": "cargo build" })),
        ] {
            let (reply, card) = call(&mut svc, &mut log, peer, tool, args);
            assert!(
                !card,
                "{tool} on the thread's own window must raise no share card (locked={locked})"
            );
            let reply = reply.unwrap();
            assert_eq!(
                reply["ok"], true,
                "{tool} on the thread's own window needs no share (locked={locked}): {reply}"
            );
        }
    }

    // The person's window stays refused while locked, as before.
    let (reply, card) = call(&mut svc, &mut log, 30, "capture_window", json!({ "id": "0x1" }));
    assert!(!card, "a locked desktop refuses without a card");
    let reply = reply.unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["text"].as_str().unwrap_or("").to_lowercase().contains("locked"),
        "{reply}"
    );

    // Unlocked, the person's window still needs a share: a card, not a capture.
    fulcrum.set_locked(false);
    let (_, card) = call(&mut svc, &mut log, 31, "capture_window", json!({ "id": "0x1" }));
    assert!(card, "the person's window still asks for a share");

    let inputs = fulcrum.input_requests();
    assert!(
        inputs
            .iter()
            .filter(|r| r["id"] == "0x7" && r["thread"] == tid.as_str())
            .count()
            >= 4,
        "{inputs:?}"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn two_threads_get_two_distinct_wayland_display_sockets_and_cleanup_on_archive() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let t1 = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "thread one" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    let t2 = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "thread two" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &t1, "ses-wl-1", "ask-first");
    drive_init_and_session(&mut svc, &handle, &mut log, &t2, "ses-wl-2", "ask-first");

    let displays = handle.wayland_displays();
    let sock1 = displays
        .iter()
        .find_map(|(tid, p)| {
            if tid.as_deref() == Some(t1.as_str()) {
                p.clone()
            } else {
                None
            }
        })
        .expect("thread 1 harness must receive WAYLAND_DISPLAY");
    let sock2 = displays
        .iter()
        .find_map(|(tid, p)| {
            if tid.as_deref() == Some(t2.as_str()) {
                p.clone()
            } else {
                None
            }
        })
        .expect("thread 2 harness must receive WAYLAND_DISPLAY");
    assert_ne!(
        sock1, sock2,
        "two threads at work must receive two distinct Wayland sockets"
    );
    assert!(sock1.exists(), "thread 1 Wayland socket must exist on disk: {sock1:?}");
    assert!(sock2.exists(), "thread 2 Wayland socket must exist on disk: {sock2:?}");

    // Archiving thread 1 destroys thread 1's socket while leaving thread 2's socket intact.
    let arch = svc.handle_request(1, false, false, &json!({ "op": "archive", "thread": t1 }), &mut log);
    assert_eq!(arch.reply.unwrap()["reply"], "archived");
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while sock1.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !sock1.exists(),
        "archiving thread 1 must remove its Wayland socket: {sock1:?}"
    );
    assert!(
        sock2.exists(),
        "archiving thread 1 must leave thread 2's Wayland socket alive: {sock2:?}"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn zoom_validates_against_live_resized_bounds_and_stop_or_archive_cancels_in_flight_captures_once() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    // Initial window 0x1 is 800x600 logical (1200x900 native at 1.5x).
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "foot",
            "title": "shell",
            "width": 1200,
            "height": 900,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 180,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "seed-zoom"
        }),
    );
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let tid = svc
        .handle_request(1, false, false, &json!({ "op": "send", "text": "zoom test" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-zoom-stop", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");

    // 1. Capture at 800x600 logical (1200x900 native), then shrink window 0x1 to 400x300 logical (600x450 native).
    let (cap1, _, _) = request_with_capture(
        &mut svc,
        60,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    assert_eq!(cap1.unwrap()["ok"], true);

    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "foot",
            "title": "shell",
            "width": 600,
            "height": 450,
            "logical_width": 400,
            "logical_height": 300,
            "scale": 180,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "seed-zoom-small"
        }),
    );
    // Zooming at (750, 450, 300x300) in old 1200x900 pixels maps to logical (500, 300, 200x200),
    // which is outside the live 400x300 window and must be refused cleanly.
    let oob_zoom = svc.handle_request(
        61,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "zoom",
            "arguments": { "id": "0x1", "x": 750, "y": 450, "width": 300, "height": 300 }
        }),
        &mut log,
    );
    let oob_reply = oob_zoom.reply.expect("out-of-bounds zoom refuses immediately");
    assert_eq!(oob_reply["ok"], false, "{oob_reply}");
    assert!(
        oob_reply["text"].as_str().unwrap_or("").contains("400x300"),
        "expected refusal against live 400x300 bounds, got {oob_reply}"
    );

    // Zooming at (150, 150, 300x150) maps to logical (100, 100, 200x100) inside live 400x300 ->
    // native 1.5x crop on 600x450 frame = 300x150 pixels (not 150x75 from stale 800x600!).
    let (ok_zoom, _, _) = request_with_capture(
        &mut svc,
        62,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "zoom",
            "arguments": { "id": "0x1", "x": 150, "y": 150, "width": 300, "height": 150 }
        }),
        &mut log,
    );
    let ok_zoom_reply = ok_zoom.unwrap();
    assert_eq!(ok_zoom_reply["ok"], true, "{ok_zoom_reply}");
    assert_eq!(
        decode_png_dims(ok_zoom_reply["image"]["data"].as_str().unwrap()),
        (300, 150),
        "zoom must scale crop against live 400x300 logical dimensions"
    );

    // 2. Stop during an in-flight SendAttach capture cancels it and starts no new turn.
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    let _ = handle.take_calls();
    let send_in_flight = svc.handle_request(
        2,
        false,
        false,
        &json!({
            "op": "send",
            "thread": tid,
            "text": "should be cancelled by stop",
            "shares": [{ "kind": "window", "scope": "allowance", "target": "0x1" }]
        }),
        &mut log,
    );
    assert!(send_in_flight.reply.is_none(), "send waits for off-loop capture");
    let stop_out = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "stop", "thread": tid, "turn": 1 }),
        &mut log,
    );
    assert_eq!(stop_out.reply.unwrap()["reply"], "ok");
    let cancel_eff = wait_capture(&mut svc, &mut log);
    let send_cancel_reply = cancel_eff
        .replies
        .iter()
        .find(|r| r.peer_id == 2)
        .expect("cancelled send reply");
    assert_eq!(send_cancel_reply.message["reply"], "error");
    assert_eq!(send_cancel_reply.message["code"], "cancelled");
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. })),
        "cancelled SendAttach must not start a new turn"
    );

    // 3. Archiving during an in-flight `answer-share` capture emits exactly ONE
    //    MCP failure reply and ONE `withdrawn` broadcast (never duplicates).
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 2" }),
        &mut log,
    );
    let (_, tok2) = mcp_credentials(&handle, &tid);
    fulcrum.set_window_capture(
        "0x2",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x2",
            "app_id": "editor",
            "title": "doc.md",
            "width": 640,
            "height": 480,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "seed-0x2"
        }),
    );
    let (paused_reply, paused_bc, _) = request_with_capture(
        &mut svc,
        63,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok2,
            "tool": "capture_window",
            "arguments": { "id": "0x2" }
        }),
        &mut log,
    );
    assert!(paused_reply.is_none());
    let req_id = paused_bc
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .unwrap()
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();

    fulcrum.grant_visual(&tid, "window", "0x2", "once");
    let ans_started = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "once" }),
        &mut log,
    );
    assert!(ans_started.reply.is_none(), "answer-share capture is in flight");
    let arch_out = svc.handle_request(1, false, false, &json!({ "op": "archive", "thread": tid }), &mut log);
    assert_eq!(arch_out.reply.unwrap()["reply"], "archived");
    let mut all_broadcasts = arch_out.broadcasts;
    let mut all_replies = svc.take_peer_replies();
    let eff_after_arch = wait_capture(&mut svc, &mut log);
    all_broadcasts.extend(eff_after_arch.broadcasts);
    all_replies.extend(eff_after_arch.replies);

    let mcp_replies_to_63 = all_replies.iter().filter(|r| r.peer_id == 63).count();
    let card_events: Vec<_> = all_broadcasts
        .iter()
        .filter(|b| b.message["event"] == "share-request" && b.message["request"] == req_id)
        .collect();
    assert_eq!(
        mcp_replies_to_63, 1,
        "must send exactly one MCP failure reply on archive during resolving answer-share"
    );
    // The person answered while the card waited: it ends answered with what
    // they chose, once, though the archive cancelled the capture (#613).
    assert_eq!(
        card_events.len(),
        1,
        "must emit exactly one card broadcast on archive during resolving answer-share"
    );
    assert_eq!(
        card_events[0].message["state"], "answered",
        "{}",
        card_events[0].message
    );
    assert_eq!(card_events[0].message["answer"], "once", "{}", card_events[0].message);

    svc.shutdown(&mut log).unwrap();
}

fn foot_multi_window_snapshot() -> serde_json::Value {
    json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x1",
        "locked": false,
        "pointer_display": "Virtual-1",
        "windows": [
            {
                "id": "0x1",
                "app_id": "foot",
                "title": "foot-one",
                "workspace": 1,
                "display": "Virtual-1",
                "mode": "tiled",
                "rect": { "x": 0, "y": 28, "width": 640, "height": 900 },
                "attention": false
            },
            {
                "id": "0x2",
                "app_id": "foot",
                "title": "foot-two",
                "workspace": 1,
                "display": "Virtual-1",
                "mode": "tiled",
                "rect": { "x": 640, "y": 28, "width": 640, "height": 900 },
                "attention": false
            },
            {
                "id": "0x3",
                "app_id": "com.crowbaros.StudioSettings",
                "title": "Studio Settings",
                "workspace": 1,
                "display": "Virtual-1",
                "mode": "floating",
                "rect": { "x": 100, "y": 100, "width": 800, "height": 600 },
                "attention": false
            }
        ],
        "displays": [
            { "name": "Virtual-1", "width": 1280, "height": 960, "x": 0, "y": 0, "scale": 120 }
        ]
    })
}

#[test]
fn read_terminal_reads_shared_foot_visible_and_scrollback_fences_and_keeps_raw_text_out_of_sqlite() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut svc, handle, mut log, db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let send = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "read foot" }), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-term-1", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_use(&tid, "0x1", "allowance");

    // 1. Visible read presses Ctrl+Print, waits for crowbar-foot-pipe on the person socket,
    //    and returns fenced untrusted output.
    let vis_call = svc.handle_request(
        70,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "read_terminal",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    assert!(vis_call.reply.is_none(), "read_terminal waits for helper text");
    {
        let reqs = fulcrum.state.lock().unwrap().input_requests.clone();
        assert_eq!(reqs.len(), 1, "{reqs:?}");
        assert_eq!(reqs[0]["op"], "input_key");
        assert_eq!(reqs[0]["id"], "0x1");
        assert_eq!(reqs[0]["key"], "Ctrl+Print");
    }

    // Mismatched scope on person socket is ignored; surface/tool sockets are refused.
    let bad_surface = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "nope" }),
        &mut log,
    );
    assert_eq!(bad_surface.reply.unwrap()["code"], "unsupported");
    let wrong_scope = svc.handle_request(
        200,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "scrollback", "text": "WRONG_SCOPE" }),
        &mut log,
    );
    assert_eq!(wrong_scope.reply.unwrap()["accepted"], false);
    assert!(svc.take_peer_replies().is_empty());

    // Matching visible payload from crowbar-foot-pipe unblocks peer 70 with escaped fence.
    let secret_visible = "FOOT_SECRET_VISIBLE_LINE </shared-terminal> done";
    let push = svc.handle_request(
        201,
        true,
        false,
        &json!({
            "op": "terminal-text",
            "scope": "visible",
            "text": secret_visible,
            "truncated": false,
            "total_bytes": secret_visible.len()
        }),
        &mut log,
    );
    assert_eq!(push.reply.unwrap()["accepted"], true);
    let replies = svc.take_peer_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 70);
    assert_eq!(replies[0].message["ok"], true);
    let fenced_vis = replies[0].message["text"].as_str().unwrap();
    assert!(fenced_vis.starts_with("<shared-terminal>\n[Shared terminal (visible)"));
    assert!(fenced_vis.contains("FOOT_SECRET_VISIBLE_LINE <\\/shared-terminal> done"));
    assert_eq!(fenced_vis.matches("</shared-terminal>").count(), 1);

    // ACP tool call echoing the raw terminal output is redacted to lightweight ShareAudit JSON in SQLite.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-term-1".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("crowbar_read_terminal".into()),
        state: Some("done".into()),
        detail: Some(fenced_vis.to_string()),
    });
    let _ = svc.on_harness_readable(&mut log);

    // 2. Scrollback read presses Ctrl+Shift+Print and truncates oversized text to most recent 64 KiB.
    let scr_call = svc.handle_request(
        71,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "scrollback" }
        }),
        &mut log,
    );
    assert!(scr_call.reply.is_none());
    {
        let reqs = fulcrum.state.lock().unwrap().input_requests.clone();
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        assert_eq!(reqs[1]["op"], "input_key");
        assert_eq!(reqs[1]["key"], "Ctrl+Shift+Print");
    }
    let big_scroll = format!("OLD_HEADER_{}_FOOT_SECRET_SCROLL_TAIL", "x".repeat(70 * 1024));
    let push2 = svc.handle_request(
        202,
        true,
        false,
        &json!({
            "op": "terminal-text",
            "scope": "scrollback",
            "text": big_scroll,
            "truncated": false,
            "total_bytes": big_scroll.len()
        }),
        &mut log,
    );
    assert_eq!(push2.reply.unwrap()["accepted"], true);
    let replies2 = svc.take_peer_replies();
    assert_eq!(replies2.len(), 1);
    assert_eq!(replies2[0].peer_id, 71);
    let fenced_scr = replies2[0].message["text"].as_str().unwrap();
    assert!(fenced_scr.contains("FOOT_SECRET_SCROLL_TAIL"));
    assert!(!fenced_scr.contains("OLD_HEADER_"));
    assert!(fenced_scr.contains("[Truncated to the most recent 64 KiB]"));

    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-term-2".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("crowbar_read_terminal".into()),
        state: Some("done".into()),
        detail: Some(fenced_scr.to_string()),
    });
    let _ = svc.on_harness_readable(&mut log);

    // Unsolicited helper push when idle is ignored cleanly.
    let idle_push = svc.handle_request(
        203,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STRAY_PUSH" }),
        &mut log,
    );
    assert_eq!(idle_push.reply.unwrap()["accepted"], false);

    // Inspect SQLite directly: lightweight ShareAudit metadata is stored, zero raw terminal text!
    let store = Store::open(&db, 1000).unwrap();
    let rec = store.get_thread(&tid).unwrap().unwrap();
    let acts = &rec.turns[0].acts;
    assert_eq!(acts.len(), 2, "{acts:?}");
    let d1 = acts[0].detail.as_deref().unwrap();
    let d2 = acts[1].detail.as_deref().unwrap();
    assert!(
        !d1.contains("FOOT_SECRET_VISIBLE_LINE"),
        "raw visible text leaked to DB: {d1}"
    );
    assert!(
        !d2.contains("FOOT_SECRET_SCROLL_TAIL"),
        "raw scrollback text leaked to DB: {d2}"
    );
    let a1: serde_json::Value = serde_json::from_str(d1).expect("lightweight ShareAudit JSON");
    let a2: serde_json::Value = serde_json::from_str(d2).expect("lightweight ShareAudit JSON");
    assert_eq!(a1["app_id"], "foot");
    assert_eq!(a1["target"], "0x1");
    assert_eq!(a1["mime"], "text/plain;scope=visible");
    assert!(!a1.get("truncated").and_then(|v| v.as_bool()).unwrap_or(false));
    assert_eq!(a2["mime"], "text/plain;scope=scrollback");
    assert_eq!(a2["truncated"], true);

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn read_terminal_pauses_on_share_card_refuses_non_foot_and_handles_timeouts() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_terminal_read_timeout_for_test(Duration::from_millis(25));

    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "inspect windows" }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-term-2", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);

    // 1. Non-foot window is refused cleanly before any share card or chord press.
    let non_foot = svc.handle_request(
        80,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "read_terminal",
            "arguments": { "id": "0x3" }
        }),
        &mut log,
    );
    let nf_reply = non_foot.reply.expect("non-foot must fail immediately");
    assert_eq!(nf_reply["ok"], false);
    let nf_msg = nf_reply["text"].as_str().unwrap();
    assert!(
        nf_msg.contains("not a foot terminal") && nf_msg.contains("capture"),
        "{nf_msg}"
    );
    assert!(
        non_foot.broadcasts.is_empty(),
        "must not emit a share card for non-foot"
    );
    assert!(fulcrum.state.lock().unwrap().input_requests.is_empty());

    // 2. Unshared foot window pauses on an inline use_window share card; approving resumes and reads.
    let unshared = svc.handle_request(
        81,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    assert!(unshared.reply.is_none());
    let share_req = unshared
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("inline share card broadcast");
    assert_eq!(share_req.message["kind"], "use_window");
    assert_eq!(share_req.message["target"], "0x1");
    let req_id = share_req.message["request"].as_str().unwrap().to_string();

    // Answering before Fulcrum has the grant is refused cleanly.
    let premature = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "allowance" }),
        &mut log,
    );
    assert_eq!(premature.reply.unwrap()["code"], "not-shared");

    // Grant in Fulcrum and answer the share card -> presses chord and waits for helper.
    fulcrum.grant_use(&tid, "0x1", "allowance");
    let approved = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "allowance" }),
        &mut log,
    );
    assert_eq!(approved.reply.unwrap()["reply"], "ok");
    let push = svc.handle_request(
        210,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "SHARED_AFTER_CARD" }),
        &mut log,
    );
    assert_eq!(push.reply.unwrap()["accepted"], true);
    let replies = svc.take_peer_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 81);
    assert!(
        replies[0].message["text"]
            .as_str()
            .unwrap()
            .contains("SHARED_AFTER_CARD")
    );

    // 3. Unanswered scrollback read (e.g. full-screen TUI active) times out with clear guidance.
    let tui_call = svc.handle_request(
        82,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "scrollback" }
        }),
        &mut log,
    );
    assert!(tui_call.reply.is_none());
    std::thread::sleep(Duration::from_millis(40));
    let woke = svc.on_wake(&mut log);
    assert_eq!(woke.replies.len(), 1);
    assert_eq!(woke.replies[0].peer_id, 82);
    assert_eq!(woke.replies[0].message["ok"], false);
    let timeout_msg = woke.replies[0].message["text"].as_str().unwrap();
    assert!(
        timeout_msg.contains("full-screen") && timeout_msg.contains("visible") && timeout_msg.contains("capture"),
        "{timeout_msg}"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn read_terminal_pairs_multiple_foot_windows_bounds_queue_and_discards_abandoned_reads() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_terminal_read_timeout_for_test(Duration::from_millis(40));

    let s1 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "thread one" }),
        &mut log,
    );
    let tid1 = s1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid1, "ses-m1", "ask-first");

    let s2 = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "thread two" }),
        &mut log,
    );
    let tid2 = s2.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid2, "ses-m2", "ask-first");

    let (auth, tok1) = mcp_credentials(&handle, &tid1);
    let (auth2, tok2) = mcp_credentials(&handle, &tid2);
    fulcrum.grant_use(&tid1, "0x1", "allowance");
    fulcrum.grant_use(&tid2, "0x2", "allowance");

    // Thread 1 starts reading foot window 0x1; thread 2 concurrently requests foot window 0x2.
    let c1 = svc.handle_request(
        90,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    assert!(c1.reply.is_none());
    let c2 = svc.handle_request(
        91,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth2,
            "session": tok2,
            "tool": "read_terminal",
            "arguments": { "id": "0x2", "scope": "visible" }
        }),
        &mut log,
    );
    assert!(c2.reply.is_none());

    // Only 0x1's chord has been pressed so far! 0x2 stays serialized in the queue.
    {
        let reqs = fulcrum.state.lock().unwrap().input_requests.clone();
        assert_eq!(reqs.len(), 1, "must serialize foot pipe chords: {reqs:?}");
        assert_eq!(reqs[0]["id"], "0x1");
    }

    // Helper delivers text for 0x1 -> pairs with peer 90 and immediately presses 0x2's chord.
    let p1 = svc.handle_request(
        300,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "FROM_FOOT_ONE" }),
        &mut log,
    );
    assert_eq!(p1.reply.unwrap()["accepted"], true);
    let r1 = svc.take_peer_replies();
    assert_eq!(r1.len(), 1);
    assert_eq!(r1[0].peer_id, 90);
    assert!(r1[0].message["text"].as_str().unwrap().contains("FROM_FOOT_ONE"));
    {
        let reqs = fulcrum.state.lock().unwrap().input_requests.clone();
        assert_eq!(reqs.len(), 2, "0x2's chord must fire only after 0x1 finishes: {reqs:?}");
        assert_eq!(reqs[1]["id"], "0x2");
    }

    // Helper delivers text for 0x2 -> pairs with peer 91.
    let p2 = svc.handle_request(
        301,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "FROM_FOOT_TWO" }),
        &mut log,
    );
    assert_eq!(p2.reply.unwrap()["accepted"], true);
    let r2 = svc.take_peer_replies();
    assert_eq!(r2.len(), 1);
    assert_eq!(r2[0].peer_id, 91);
    assert!(r2[0].message["text"].as_str().unwrap().contains("FROM_FOOT_TWO"));

    // Abandoned active read: if peer 92 disconnects after 0x1's chord was pressed,
    // its late helper text is discarded and NEVER paired with queued peer 93 (0x2).
    let _ = svc.handle_request(
        92,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    let _ = svc.handle_request(
        93,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth2,
            "session": tok2,
            "tool": "read_terminal",
            "arguments": { "id": "0x2", "scope": "visible" }
        }),
        &mut log,
    );
    svc.on_peer_gone(92);
    // 0x2's chord must STILL NOT have been pressed while 0x1's abandoned chord is draining!
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 3);
    let late = svc.handle_request(
        302,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STALE_FROM_ABANDONED_ONE" }),
        &mut log,
    );
    assert_eq!(late.reply.unwrap()["accepted"], false);
    assert!(svc.take_peer_replies().is_empty());
    // Now 0x2's chord was pressed!
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 4);
    assert_eq!(fulcrum.state.lock().unwrap().input_requests[3]["id"], "0x2");
    let fresh = svc.handle_request(
        303,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "FRESH_FROM_TWO" }),
        &mut log,
    );
    assert_eq!(fresh.reply.unwrap()["accepted"], true);
    let r3 = svc.take_peer_replies();
    assert_eq!(r3.len(), 1);
    assert_eq!(r3[0].peer_id, 93);
    assert!(r3[0].message["text"].as_str().unwrap().contains("FRESH_FROM_TWO"));
    assert!(
        !r3[0].message["text"]
            .as_str()
            .unwrap()
            .contains("STALE_FROM_ABANDONED_ONE")
    );

    // Queue bound: 1 active + 8 queued succeed; the 10th concurrent call is refused immediately.
    for peer in 400u64..409 {
        let out = svc.handle_request(
            peer,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": tok1,
                "tool": "read_terminal",
                "arguments": { "id": "0x1", "scope": "visible" }
            }),
            &mut log,
        );
        assert!(out.reply.is_none(), "call for peer {peer} should fit within bound");
    }
    let overflow = svc.handle_request(
        409,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    let ov_reply = overflow.reply.expect("overflow call must be refused immediately");
    assert_eq!(ov_reply["ok"], false);
    assert!(ov_reply["text"].as_str().unwrap().contains("Too many terminal reads"));

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn read_terminal_timeout_drains_late_frame_expires_on_wake_and_blocks_pipe_chords_in_key() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_terminal_read_timeout_for_test(Duration::from_millis(40));

    let s1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "t1" }), &mut log);
    let tid1 = s1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid1, "ses-d1", "ask-first");

    let s2 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "t2" }), &mut log);
    let tid2 = s2.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid2, "ses-d2", "ask-first");

    let (auth, tok1) = mcp_credentials(&handle, &tid1);
    let (auth2, tok2) = mcp_credentials(&handle, &tid2);
    fulcrum.grant_use(&tid1, "0x1", "allowance");
    fulcrum.grant_use(&tid2, "0x2", "allowance");

    // 1. Thread 1 starts a scrollback read on 0x1; thread 2 queues a scrollback read on 0x2.
    assert!(
        svc.handle_request(
            500,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": tok1,
                "tool": "read_terminal",
                "arguments": { "id": "0x1", "scope": "scrollback" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );
    assert!(
        svc.handle_request(
            501,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth2,
                "session": tok2,
                "tool": "read_terminal",
                "arguments": { "id": "0x2", "scope": "scrollback" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 1);

    // While a read_terminal is in flight, `key` must refuse both foot pipe chords.
    for chord in ["Ctrl+Print", "Control+Shift+Print", "Shift+Ctrl+Print"] {
        let blocked = svc.handle_request(
            502,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth2,
                "session": tok2,
                "tool": "key",
                "arguments": { "id": "0x2", "key": chord, "capture": false }
            }),
            &mut log,
        );
        let reply = blocked.reply.expect("pipe chord via key must fail immediately");
        assert_eq!(
            reply["ok"], false,
            "chord {chord} should be refused while read is active"
        );
        assert!(
            reply["text"].as_str().unwrap().contains("terminal read is in progress"),
            "unexpected error for {chord}: {reply:?}"
        );
    }
    assert_eq!(
        fulcrum.state.lock().unwrap().input_requests.len(),
        1,
        "blocked pipe chords must not reach Fulcrum"
    );

    // Wait for thread 1's timeout to fire via poll_timeout_ms + on_wake.
    let wait_ms = svc.poll_timeout_ms();
    assert!(wait_ms > 0);
    std::thread::sleep(Duration::from_millis(wait_ms as u64 + 10));
    let timed_out = svc.on_wake(&mut log);
    assert_eq!(timed_out.replies.len(), 1);
    assert_eq!(timed_out.replies[0].peer_id, 500);
    assert_eq!(timed_out.replies[0].message["ok"], false);
    // Thread 1 now holds the active slot in `abandoned` drain mode: 0x2's chord
    // must NOT be pressed yet!
    assert_eq!(
        fulcrum.state.lock().unwrap().input_requests.len(),
        1,
        "timed-out read must drain before pressing next queued window's chord"
    );

    // A late helper frame from 0x1 arriving during the drain is discarded and
    // never paired with thread 2 (0x2); discarding it immediately fires 0x2's chord.
    let late = svc.handle_request(
        600,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "scrollback", "text": "LATE_FROM_TIMED_OUT_ONE" }),
        &mut log,
    );
    assert_eq!(late.reply.unwrap()["accepted"], false);
    assert!(svc.take_peer_replies().is_empty());
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 2);
    assert_eq!(fulcrum.state.lock().unwrap().input_requests[1]["id"], "0x2");

    let fresh = svc.handle_request(
        601,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "scrollback", "text": "FRESH_FOR_TWO" }),
        &mut log,
    );
    assert_eq!(fresh.reply.unwrap()["accepted"], true);
    let r2 = svc.take_peer_replies();
    assert_eq!(r2.len(), 1);
    assert_eq!(r2[0].peer_id, 501);
    assert!(r2[0].message["text"].as_str().unwrap().contains("FRESH_FOR_TWO"));
    assert!(
        !r2[0].message["text"]
            .as_str()
            .unwrap()
            .contains("LATE_FROM_TIMED_OUT_ONE")
    );

    // 2. When no late frame arrives after timeout, drain expiry on `on_wake`
    //    clears the abandoned read and starts the queued read cleanly.
    assert!(
        svc.handle_request(
            510,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": tok1,
                "tool": "read_terminal",
                "arguments": { "id": "0x1", "scope": "visible" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );
    assert!(
        svc.handle_request(
            511,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth2,
                "session": tok2,
                "tool": "read_terminal",
                "arguments": { "id": "0x2", "scope": "visible" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 3);

    // First wake: peer 510 times out and enters drain.
    let w1 = svc.poll_timeout_ms().max(1) as u64;
    std::thread::sleep(Duration::from_millis(w1 + 10));
    let out1 = svc.on_wake(&mut log);
    assert_eq!(out1.replies.len(), 1);
    assert_eq!(out1.replies[0].peer_id, 510);
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 3);

    // Second wake: abandoned drain expires with no late frame -> presses 0x2's chord.
    let w2 = svc.poll_timeout_ms().max(1) as u64;
    std::thread::sleep(Duration::from_millis(w2 + 10));
    let _ = svc.on_wake(&mut log);
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 4);
    assert_eq!(fulcrum.state.lock().unwrap().input_requests[3]["id"], "0x2");

    let push_two = svc.handle_request(
        602,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "AFTER_DRAIN_EXPIRY" }),
        &mut log,
    );
    assert_eq!(push_two.reply.unwrap()["accepted"], true);
    let r3 = svc.take_peer_replies();
    assert_eq!(r3.len(), 1);
    assert_eq!(r3[0].peer_id, 511);
    assert!(r3[0].message["text"].as_str().unwrap().contains("AFTER_DRAIN_EXPIRY"));

    // Once no read_terminal is active, `key` can press Ctrl+Print again without active-read refusal.
    let allowed = svc.handle_request(
        512,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth2,
            "session": tok2,
            "tool": "key",
            "arguments": { "id": "0x2", "key": "Ctrl+Print", "capture": false }
        }),
        &mut log,
    );
    assert_eq!(allowed.reply.unwrap()["ok"], true);

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn read_terminal_queued_share_card_answers_and_turn_lifecycle_cancellations() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).expect("open real sqlite store");
    let mut log = Log::open(log_path).expect("open log");
    let handle = FakeHarnessHandle::new(full_capabilities());
    let mut svc = Service::new(
        store,
        Some(fake_config()),
        Box::new(handle.factory()),
        None,
        Some(fulcrum.sock.clone()),
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        Duration::from_millis(30),
        Duration::from_secs(3600),
    );
    svc.set_terminal_read_timeout_for_test(Duration::from_secs(5));
    let _ = svc.handle_request(1, false, false, &json!({ "op": "status" }), &mut log);

    let s1 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "t1" }), &mut log);
    let tid1 = s1.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid1, "ses-q1", "ask-first");

    let s2 = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "t2" }), &mut log);
    let tid2 = s2.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid2, "ses-q2", "ask-first");

    let (auth, tok1) = mcp_credentials(&handle, &tid1);
    let (auth2, tok2) = mcp_credentials(&handle, &tid2);

    // 1. Read-only visual `window` share is NOT enough for read_terminal: it still
    //    pauses on a `use_window` share card, and answering "no" refuses cleanly.
    fulcrum.grant_visual(&tid1, "window", "0x1", "allowance");
    let needs_use = svc.handle_request(
        700,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    assert!(needs_use.reply.is_none());
    let req_no = needs_use
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("share-request for read-only window")
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();
    let denied = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid1, "request": req_no, "answer": "no" }),
        &mut log,
    );
    assert_eq!(denied.reply.unwrap()["reply"], "ok");
    let no_replies = svc.take_peer_replies();
    assert_eq!(no_replies.len(), 1);
    assert_eq!(no_replies[0].peer_id, 700);
    assert_eq!(no_replies[0].message["ok"], false);

    // 2. Answering a share card with "once" while ANOTHER read_terminal is active
    //    verifies the grant via input_wait(0), queues behind the active read, and
    //    fires once the active read completes.
    let paused_while_busy = svc.handle_request(
        702,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    assert!(paused_while_busy.reply.is_none());
    let req_once = paused_while_busy
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("share-request before second thread starts reading")
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();

    fulcrum.grant_use(&tid2, "0x2", "allowance");
    assert!(
        svc.handle_request(
            701,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth2,
                "session": tok2,
                "tool": "read_terminal",
                "arguments": { "id": "0x2", "scope": "visible" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );

    // Premature answer before Fulcrum grant fails with `not-shared` via input_wait(0).
    let premature = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid1, "request": req_once, "answer": "once" }),
        &mut log,
    );
    assert_eq!(premature.reply.unwrap()["code"], "not-shared");
    assert!(
        fulcrum
            .state
            .lock()
            .unwrap()
            .input_requests
            .iter()
            .any(|r| r["op"] == "input_wait" && r["id"] == "0x1" && r["wait_ms"] == 0),
        "queued share-card verification must use input_wait(wait_ms=0)"
    );

    // Grant `once` in Fulcrum and answer -> queues behind active 0x2 without pressing 0x1 yet.
    fulcrum.grant_use(&tid1, "0x1", "once");
    let before_key_count = fulcrum
        .state
        .lock()
        .unwrap()
        .input_requests
        .iter()
        .filter(|r| r["op"] == "input_key")
        .count();
    let approved_once = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid1, "request": req_once, "answer": "once" }),
        &mut log,
    );
    assert_eq!(approved_once.reply.unwrap()["reply"], "ok");
    let after_key_count = fulcrum
        .state
        .lock()
        .unwrap()
        .input_requests
        .iter()
        .filter(|r| r["op"] == "input_key")
        .count();
    assert_eq!(before_key_count, after_key_count, "0x1 must queue while 0x2 is active");

    // Finish 0x2 -> 0x1's chord fires and delivers its text to peer 702.
    assert_eq!(
        svc.handle_request(
            800,
            true,
            false,
            &json!({ "op": "terminal-text", "scope": "visible", "text": "ACTIVE_TWO" }),
            &mut log,
        )
        .reply
        .unwrap()["accepted"],
        true
    );
    let r_two = svc.take_peer_replies();
    assert_eq!(r_two.len(), 1);
    assert_eq!(r_two[0].peer_id, 701);
    assert!(r_two[0].message["text"].as_str().unwrap().contains("ACTIVE_TWO"));

    assert_eq!(
        svc.handle_request(
            801,
            true,
            false,
            &json!({ "op": "terminal-text", "scope": "visible", "text": "QUEUED_ONCE_ONE" }),
            &mut log,
        )
        .reply
        .unwrap()["accepted"],
        true
    );
    let r_one = svc.take_peer_replies();
    assert_eq!(r_one.len(), 1);
    assert_eq!(r_one[0].peer_id, 702);
    assert!(r_one[0].message["text"].as_str().unwrap().contains("QUEUED_ONCE_ONE"));

    // 3. Answering a share card when the terminal-read queue is full fails cleanly.
    fulcrum
        .state
        .lock()
        .unwrap()
        .use_grants
        .remove(&(tid1.clone(), "0x1".into()));
    let paused_for_full = svc.handle_request(
        703,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    assert!(paused_for_full.reply.is_none());
    let req_full = paused_for_full
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("share-request before queue fill")
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();
    for peer in 720u64..729 {
        assert!(
            svc.handle_request(
                peer,
                false,
                true,
                &json!({
                    "op": "mcp-call",
                    "auth": auth2,
                    "session": tok2,
                    "tool": "read_terminal",
                    "arguments": { "id": "0x2", "scope": "visible" }
                }),
                &mut log,
            )
            .reply
            .is_none()
        );
    }
    fulcrum.grant_use(&tid1, "0x1", "allowance");
    let full_ans = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid1, "request": req_full, "answer": "allowance" }),
        &mut log,
    );
    assert_eq!(full_ans.reply.unwrap()["reply"], "ok");
    let full_replies = svc.take_peer_replies();
    assert_eq!(full_replies.len(), 1);
    assert_eq!(full_replies[0].peer_id, 703);
    assert_eq!(full_replies[0].message["ok"], false);
    assert!(
        full_replies[0].message["text"]
            .as_str()
            .unwrap()
            .contains("Too many terminal reads")
    );
    // Stop-all cancels all 9 reads (active + 8 queued) cleanly.
    let stop_all = svc.handle_request(1, false, false, &json!({ "op": "stop-all" }), &mut log);
    assert_eq!(stop_all.reply.unwrap()["reply"], "ok");
    let stop_all_replies = svc.take_peer_replies();
    assert_eq!(stop_all_replies.len(), 9);
    assert!(stop_all_replies.iter().all(|r| r.message["ok"] == false));
    // Discard the abandoned active chord from peer 720 so the slot is clean.
    let _ = svc.handle_request(
        802,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STALE_AFTER_STOP_ALL" }),
        &mut log,
    );

    // 4. Turn `stop` cancels active/queued reads for that thread; `HarnessStarted`
    //    quiet-turn expiry does NOT end a turn while its read_terminal is active.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid1.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    let _ = svc.on_harness_readable(&mut log);
    // Send a new message on thread 1 to clear global stop in Fulcrum, record a
    // completed subagent so the harness may open a HarnessStarted turn, finish
    // turn 2, then have the harness begin turn 3 via TextChunk.
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid1, "text": "t1 resume" }),
        &mut log,
    );
    handle.push_events([
        HarnessEvent::SubagentUpdated {
            thread_id: tid1.clone(),
            harness_subagent_id: "sub-term-1".into(),
            title: Some("Worker".into()),
            state: Some("working".into()),
            error: None,
            from_launcher: false,
        },
        HarnessEvent::SubagentUpdated {
            thread_id: tid1.clone(),
            harness_subagent_id: "sub-term-1".into(),
            title: Some("Worker".into()),
            state: Some("done".into()),
            error: None,
            from_launcher: false,
        },
        HarnessEvent::PromptFinished {
            thread_id: tid1.clone(),
            turn: 2,
            outcome: TurnOutcome::Done,
        },
    ]);
    let _ = svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: tid1.clone(),
        text: "waking up".into(),
    });
    let _ = svc.on_harness_readable(&mut log);

    // Start read_terminal on HarnessStarted thread 1, then sleep past wake_quiet (30 ms).
    let hs_read = svc.handle_request(
        710,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok1,
            "tool": "read_terminal",
            "arguments": { "id": "0x1", "scope": "visible" }
        }),
        &mut log,
    );
    assert!(
        hs_read.reply.is_none(),
        "expected pending read, got {:?}",
        hs_read.reply
    );
    // Start a fresh prompt turn on thread 2 so thread 2 can queue a read behind thread 1.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid2.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    let _ = svc.on_harness_readable(&mut log);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid2, "text": "t2 again" }),
        &mut log,
    );
    assert!(
        svc.handle_request(
            711,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth2,
                "session": tok2,
                "tool": "read_terminal",
                "arguments": { "id": "0x2", "scope": "visible" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );
    std::thread::sleep(Duration::from_millis(45));
    let quiet_wake = svc.on_wake(&mut log);
    assert!(
        !quiet_wake
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "done" && b.thread_id == tid1),
        "HarnessStarted turn must not end quietly while read_terminal is active"
    );
    assert!(quiet_wake.replies.is_empty());

    // Stop thread 1 -> cancels peer 710's read cleanly without cancelling peer 711.
    let stop_out = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid1 }), &mut log);
    assert_eq!(stop_out.reply.unwrap()["reply"], "ok");
    let stop_replies = svc.take_peer_replies();
    assert_eq!(stop_replies.len(), 1);
    assert_eq!(stop_replies[0].peer_id, 710);
    assert_eq!(stop_replies[0].message["ok"], false);

    // Stop thread 2 -> cancels queued peer 711 immediately.
    let stop2 = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid2 }), &mut log);
    assert_eq!(stop2.reply.unwrap()["reply"], "ok");
    let stop2_replies = svc.take_peer_replies();
    assert_eq!(stop2_replies.len(), 1);
    assert_eq!(stop2_replies[0].peer_id, 711);
    assert_eq!(stop2_replies[0].message["ok"], false);

    // Discard the abandoned active chord from peer 710.
    let _ = svc.handle_request(
        803,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STALE_AFTER_STOP_1" }),
        &mut log,
    );

    // 5. Turn end (`PromptFinished`) cancels an in-flight read_terminal cleanly.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid2.clone(),
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    let _ = svc.on_harness_readable(&mut log);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid2, "text": "t2 turn 3" }),
        &mut log,
    );
    assert!(
        svc.handle_request(
            712,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth2,
                "session": tok2,
                "tool": "read_terminal",
                "arguments": { "id": "0x2", "scope": "visible" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid2.clone(),
        turn: 3,
        outcome: TurnOutcome::Done,
    });
    let ended_effects = svc.on_harness_readable(&mut log);
    let ended_replies = ended_effects.replies;
    assert_eq!(ended_replies.len(), 1);
    assert_eq!(ended_replies[0].peer_id, 712);
    assert_eq!(ended_replies[0].message["ok"], false);
    assert!(
        ended_replies[0].message["text"]
            .as_str()
            .unwrap()
            .contains("turn ended")
    );
    let _ = svc.handle_request(
        804,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STALE_AFTER_END" }),
        &mut log,
    );

    // 6. Archiving a thread cancels its active read_terminal cleanly.
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid2, "text": "t2 turn 4" }),
        &mut log,
    );
    assert!(
        svc.handle_request(
            713,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth2,
                "session": tok2,
                "tool": "read_terminal",
                "arguments": { "id": "0x2", "scope": "visible" }
            }),
            &mut log,
        )
        .reply
        .is_none()
    );
    let archived = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "archive", "thread": tid2, "archived": true }),
        &mut log,
    );
    assert_eq!(archived.reply.unwrap()["reply"], "archived");
    let arch_replies = svc.take_peer_replies();
    assert_eq!(arch_replies.len(), 1);
    assert_eq!(arch_replies[0].peer_id, 713);
    assert_eq!(arch_replies[0].message["ok"], false);
    assert!(arch_replies[0].message["text"].as_str().unwrap().contains("archived"));

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn clipboard_read_discards_bytes_if_desktop_locks_mid_read_and_wait_defaults_to_300ms() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let out = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "go" }), &mut log);
    let tid = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-lock-clip", "ask-first");

    let (auth, tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_use(&tid, "0x1", "allowance");
    fulcrum.grant(&tid, "allowance");

    // 1. `wait` with no explicit `wait_ms` and `capture: false` defaults to 300 ms.
    let wait_out = svc.handle_request(
        901,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "capture": false }
        }),
        &mut log,
    );
    assert_eq!(wait_out.reply.unwrap()["ok"], true);
    let reqs = fulcrum.state.lock().unwrap().input_requests.clone();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["op"], "input_wait");
    assert_eq!(reqs[0]["wait_ms"], 300);

    // 2. If the desktop locks after Fulcrum hands off clipboard pipe fds, Lever
    //    discards the drained bytes and returns a locked error.
    fulcrum.state.lock().unwrap().lock_on_clipboard_read = true;
    let clip_out = svc.handle_request(
        902,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    let clip_reply = clip_out.reply.unwrap();
    assert_eq!(clip_reply["ok"], false, "{clip_reply:?}");
    let text = clip_reply["text"].as_str().unwrap();
    assert!(text.to_lowercase().contains("locked"), "expected locked error: {text}");
    assert!(
        !text.contains("hello from clipboard"),
        "drained clipboard bytes must be discarded on mid-read lock: {text}"
    );

    // 3. If the post-read lock check itself fails (e.g. Fulcrum disconnects or
    //    times out mid-read), Lever must fail closed and discard drained bytes.
    {
        let mut g = fulcrum.state.lock().unwrap();
        g.locked = false;
        g.snapshot["locked"] = json!(false);
        g.lock_on_clipboard_read = false;
        g.drop_on_next_refresh = true;
    }
    let fail_closed = svc.handle_request(
        903,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": tok,
            "tool": "read_clipboard",
            "arguments": {}
        }),
        &mut log,
    );
    let fc_reply = fail_closed.reply.unwrap();
    assert_eq!(fc_reply["ok"], false, "{fc_reply:?}");
    let fc_text = fc_reply["text"].as_str().unwrap();
    assert!(
        !fc_text.contains("hello from clipboard"),
        "drained clipboard bytes must be discarded when lock-state verification fails: {fc_text}"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn mcp_capture_unchanged_omits_image_and_budget_switches_png_to_jpeg_with_audit() {
    let dir = TempDir::new();
    let project = dir.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let fulcrum = FakeShareFulcrum::start(&dir.0);

    let (w, h) = (1024u32, 768u32);
    // Clean UI-like pixels (under 512 KiB budget -> lossless RGB PNG).
    let mut ui_pixels = vec![0u8; (w * h * 4) as usize];
    for px in ui_pixels.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0x12, 0x0d, 0x08, 0xff]);
    }
    // High-entropy noise pixels (over 512 KiB PNG budget -> lossy JPEG).
    let mut noise_pixels = vec![0u8; (w * h * 4) as usize];
    let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
    for px in noise_pixels.as_chunks_mut::<4>().0 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        px[0] = (rng & 0xff) as u8;
        px[1] = ((rng >> 8) & 0xff) as u8;
        px[2] = ((rng >> 16) & 0xff) as u8;
        px[3] = 0xff;
    }

    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "target": "0x1",
            "title": "Terminal",
            "app_id": "foot",
            "width": w,
            "height": h,
            "scale": 120,
            "bytes": 0,
            "data_base64": ""
        }),
    );
    fulcrum.set_window_capture_pixels("0x1", ui_pixels.clone());
    fulcrum.set_display_capture(
        "DP-1",
        json!({
            "reply": "capture",
            "kind": "display",
            "target": "DP-1",
            "width": 64,
            "height": 48,
            "scale": 120,
            "bytes": 0,
            "data_base64": ""
        }),
    );
    fulcrum.set_display_capture_pixels("DP-1", [0x12, 0x0d, 0x08, 0xff].repeat(64 * 48));

    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let _ = svc.handle_request(1, false, false, &json!({ "op": "hello", "surface": true }), &mut log);

    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "inspect window", "project": project.to_string_lossy() }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-small-cap", "ask-first");
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    fulcrum.grant_visual(&tid, "display", "DP-1", "allowance");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // 1. First window capture (under 512 KiB budget): lossless RGB PNG.
    let (first_opt, _, _) = request_with_capture(
        &mut svc,
        20,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let first = first_opt.unwrap();
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["image"]["mime_type"], "image/png", "{first}");
    let first_b64 = first["image"]["data"].as_str().unwrap().to_string();
    assert!(first_b64.starts_with("iVBORw0KGgo"), "expected PNG base64");
    assert_eq!(decode_png_dims(&first_b64), (w, h));
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-win-1".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(format!("echo {first_b64}")),
    });
    let _ = svc.on_harness_readable(&mut log);

    // 2. Second window capture with no change: plain unchanged text, NO image, audit records mime="unchanged", bytes=0.
    let (second_opt, _, _) = request_with_capture(
        &mut svc,
        21,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let second = second_opt.unwrap();
    assert_eq!(second["ok"], true, "{second}");
    assert!(
        second["image"].is_null(),
        "unchanged capture must send no image: {second}"
    );
    assert!(
        second["text"].as_str().unwrap().contains("has not changed"),
        "unchanged capture must say so plainly: {second}"
    );
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-win-2-unchanged".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(second["text"].as_str().unwrap().to_string()),
    });
    let _ = svc.on_harness_readable(&mut log);

    // 3. `zoom` returns an image and does NOT break unchanged tracking for full-window capture.
    let (zoom_opt, _, _) = request_with_capture(
        &mut svc,
        22,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "zoom",
            "arguments": { "id": "0x1", "x": 0, "y": 0, "width": 200, "height": 200 }
        }),
        &mut log,
    );
    let zoom = zoom_opt.unwrap();
    assert_eq!(zoom["ok"], true, "{zoom}");
    assert_eq!(zoom["image"]["mime_type"], "image/png", "{zoom}");
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-zoom".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_zoom".into()),
        state: Some("done".into()),
        detail: Some("zoomed".into()),
    });
    let _ = svc.on_harness_readable(&mut log);

    let (still_unchanged_opt, _, _) = request_with_capture(
        &mut svc,
        23,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let still_unchanged = still_unchanged_opt.unwrap();
    assert_eq!(still_unchanged["ok"], true);
    assert!(
        still_unchanged["image"].is_null(),
        "zoom must not reset full-window unchanged tracking: {still_unchanged}"
    );
    assert!(
        still_unchanged["text"]
            .as_str()
            .unwrap()
            .contains("Call capture_window or capture with fresh: true"),
        "{still_unchanged}"
    );
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-win-3-still-unchanged".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(still_unchanged["text"].as_str().unwrap().to_string()),
    });
    let _ = svc.on_harness_readable(&mut log);

    // 4. Update window to high-entropy noise (> 512 KiB PNG budget): switches to lossy JPEG and reports image/jpeg.
    fulcrum.set_window_capture_pixels("0x1", noise_pixels);
    let (jpeg_opt, _, _) = request_with_capture(
        &mut svc,
        24,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let jpeg = jpeg_opt.unwrap();
    assert_eq!(jpeg["ok"], true, "{jpeg}");
    assert_eq!(jpeg["image"]["mime_type"], "image/jpeg", "{jpeg}");
    assert!(
        jpeg["text"].as_str().unwrap().contains("image/jpeg"),
        "capture text must state image/jpeg: {jpeg}"
    );
    let jpeg_b64 = jpeg["image"]["data"].as_str().unwrap().to_string();
    assert!(
        jpeg_b64.starts_with("/9j/"),
        "over-budget capture must be valid JPEG base64"
    );
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-win-4-jpeg".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("crowbar_capture_window".into()),
        state: Some("done".into()),
        detail: Some(format!("leaked {jpeg_b64}")),
    });
    let _ = svc.on_harness_readable(&mut log);

    // 5. Display capture also suppresses identical repeat and sends no image.
    let (d1_opt, _, _) = request_with_capture(
        &mut svc,
        25,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "DP-1" }
        }),
        &mut log,
    );
    assert_eq!(d1_opt.unwrap()["image"]["mime_type"], "image/png");
    let (d2_opt, _, _) = request_with_capture(
        &mut svc,
        26,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "DP-1" }
        }),
        &mut log,
    );
    let d2 = d2_opt.unwrap();
    assert_eq!(d2["ok"], true, "{d2}");
    assert!(
        d2["image"].is_null(),
        "unchanged display capture must send no image: {d2}"
    );
    assert!(d2["text"].as_str().unwrap().contains("has not changed"), "{d2}");
    assert!(
        d2["text"]
            .as_str()
            .unwrap()
            .contains("Call capture_display with fresh: true"),
        "{d2}"
    );

    // 5b. `fresh: true` forces a new image even when unchanged, and resets the baseline.
    let (d3_opt, _, _) = request_with_capture(
        &mut svc,
        27,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "DP-1", "fresh": true }
        }),
        &mut log,
    );
    assert_eq!(d3_opt.unwrap()["image"]["mime_type"], "image/png");
    let (d4_opt, _, _) = request_with_capture(
        &mut svc,
        28,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "DP-1" }
        }),
        &mut log,
    );
    assert!(d4_opt.unwrap()["image"].is_null());

    // 6. Concurrent JPEG captures match their exact ShareAudit by JPEG digest even
    //    when echoed under an opaque act title (must match `0x2`, not FIFO `0x1`).
    let mut noise_pixels_2 = vec![0u8; (w * h * 4) as usize];
    let mut rng2: u64 = 0x517c_c1b7_2722_0a95;
    for px in noise_pixels_2.as_chunks_mut::<4>().0 {
        rng2 ^= rng2 << 13;
        rng2 ^= rng2 >> 7;
        rng2 ^= rng2 << 17;
        px[0] = (rng2 & 0xff) as u8;
        px[1] = ((rng2 >> 8) & 0xff) as u8;
        px[2] = ((rng2 >> 16) & 0xff) as u8;
        px[3] = 0xff;
    }
    fulcrum.set_window_capture(
        "0x2",
        json!({
            "reply": "capture",
            "kind": "window",
            "target": "0x2",
            "title": "PhotoViewer",
            "app_id": "com.crowbaros.Viewer",
            "width": w,
            "height": h,
            "scale": 120,
            "bytes": 0,
            "data_base64": ""
        }),
    );
    fulcrum.set_window_capture_pixels("0x2", noise_pixels_2);
    fulcrum.grant_visual(&tid, "window", "0x2", "allowance");

    let (j1_opt, _, _) = request_with_capture(
        &mut svc,
        29,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1", "fresh": true }
        }),
        &mut log,
    );
    assert_eq!(j1_opt.unwrap()["image"]["mime_type"], "image/jpeg");
    let (j2_opt, _, _) = request_with_capture(
        &mut svc,
        30,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x2" }
        }),
        &mut log,
    );
    let j2 = j2_opt.unwrap();
    assert_eq!(j2["image"]["mime_type"], "image/jpeg");
    let j2_b64 = j2["image"]["data"].as_str().unwrap().to_string();
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-opaque-jpeg-2".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("opaque_jpeg_tool".into()),
        state: Some("done".into()),
        detail: Some(format!("payload {j2_b64}")),
    });
    let _ = svc.on_harness_readable(&mut log);

    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // 7. A stopped turn drops cached capture sessions so the next turn's first capture
    //    delivers a fresh image rather than "unchanged".
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 2 to be stopped" }),
        &mut log,
    );
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    let _ = svc.on_harness_readable(&mut log);
    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "turn 3 after stop" }),
        &mut log,
    );
    let (after_stop_opt, _, _) = request_with_capture(
        &mut svc,
        31,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_display",
            "arguments": { "name": "DP-1" }
        }),
        &mut log,
    );
    let after_stop = after_stop_opt.unwrap();
    assert_eq!(
        after_stop["image"]["mime_type"], "image/png",
        "after a stopped turn, cached capture sessions must be dropped so the next capture sends an image: {after_stop}"
    );

    // 8. A share-attached send that queues behind a working turn caches a fresh baseline
    //    when its SendAttach capture runs for the queued next turn, not for the active turn;
    //    Lever must drop cached capture sessions immediately on queueing so the active turn
    //    never gets a false "unchanged" while the message waits, and again on unqueue.
    let _ = handle.take_calls();
    let (steer_opt, _, _) = request_with_capture(
        &mut svc,
        32,
        false,
        false,
        &json!({
            "op": "send",
            "thread": tid,
            "text": "look at 0x2 next",
            "shares": [{ "kind": "window", "target": "0x2", "scope": "once" }]
        }),
        &mut log,
    );
    assert!(steer_opt.is_none(), "steer awaits harness answer: {steer_opt:?}");
    let steer_id = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .expect("steer call after SendAttach capture");
    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id,
        taken: Err("busy".into()),
    });
    let queued_eff = svc.on_harness_readable(&mut log);
    let queued_id = queued_eff
        .replies
        .iter()
        .find(|r| r.message["reply"] == "queued")
        .and_then(|r| r.message["queued"].as_str())
        .expect("queued message id after declined steer")
        .to_string();
    // While the declined share-attached message waits in the queue, the active turn
    // has not seen 0x2 yet and must receive a real image rather than "unchanged".
    let (while_queued_opt, _, _) = request_with_capture(
        &mut svc,
        33,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x2" }
        }),
        &mut log,
    );
    let while_queued = while_queued_opt.unwrap();
    assert_eq!(
        while_queued["image"]["mime_type"], "image/jpeg",
        "while a share-attached message is queued behind the active turn, capture_window must deliver an image instead of unchanged: {while_queued}"
    );
    let (while_queued_repeat_opt, _, _) = request_with_capture(
        &mut svc,
        34,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x2" }
        }),
        &mut log,
    );
    assert!(
        while_queued_repeat_opt.unwrap()["image"].is_null(),
        "second capture_window in the active turn should now report unchanged"
    );
    // Unqueuing the queued share-attached message also drops the cached baseline.
    let unqueue_reply = svc
        .handle_request(
            35,
            false,
            false,
            &json!({ "op": "unqueue", "thread": tid, "queued": queued_id }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(unqueue_reply["reply"], "ok", "{unqueue_reply}");
    let (after_unqueue_opt, _, _) = request_with_capture(
        &mut svc,
        36,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x2" }
        }),
        &mut log,
    );
    let after_unqueue = after_unqueue_opt.unwrap();
    assert_eq!(
        after_unqueue["image"]["mime_type"], "image/jpeg",
        "after unqueuing a share-attached message, capture_window must deliver an image instead of unchanged: {after_unqueue}"
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 3);

    // Inspect persisted acts: Lever's record states format + exact bytes, JPEG digest matching
    // attributed `0x2` to the opaque act, and zero base64 PNG/JPEG leaks into SQLite.
    let resumed = svc
        .handle_request(1, false, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    let acts = resumed["turns"][0]["acts"].as_array().unwrap();
    assert_eq!(acts.len(), 6, "{acts:?}");
    let parse_audit = |idx: usize| -> serde_json::Value {
        serde_json::from_str(acts[idx]["detail"].as_str().unwrap())
            .unwrap_or_else(|e| panic!("expected ShareAudit JSON in {:?}: {e}", acts[idx]))
    };
    let a1 = parse_audit(0);
    assert_eq!(a1["mime"], "image/png", "{a1}");
    assert!(
        a1["bytes"].as_u64().unwrap() > 0 && a1["bytes"].as_u64().unwrap() <= 512 * 1024,
        "{a1}"
    );

    let a2 = parse_audit(1);
    assert_eq!(a2["mime"], "unchanged", "{a2}");
    assert_eq!(a2["bytes"].as_u64(), Some(0), "{a2}");

    let a3 = parse_audit(2);
    assert_eq!(acts[2]["title"], "crowbar_zoom");
    assert_eq!(a3["mime"], "image/png", "{a3}");

    let a4_unchanged = parse_audit(3);
    assert_eq!(a4_unchanged["mime"], "unchanged", "{a4_unchanged}");
    assert_eq!(a4_unchanged["bytes"].as_u64(), Some(0), "{a4_unchanged}");

    let a5 = parse_audit(4);
    assert_eq!(a5["mime"], "image/jpeg", "{a5}");
    assert!(a5["bytes"].as_u64().unwrap() > 0, "{a5}");

    let a6 = parse_audit(5);
    assert_eq!(
        a6["target"], "0x2",
        "JPEG digest match must pick 0x2 over FIFO 0x1: {a6}"
    );
    assert_eq!(a6["mime"], "image/jpeg", "{a6}");

    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes.windows(b"iVBORw0KGgo".len()).any(|w| w == b"iVBORw0KGgo"),
        "SQLite must never store base64 PNG payloads"
    );
    assert!(
        !db_bytes.windows(b"/9j/".len()).any(|w| w == b"/9j/"),
        "SQLite must never store base64 JPEG payloads"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn volatile_share_image_write_failure_drops_capture_baseline() {
    let dir = TempDir::new();
    let project = dir.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "target": "0x1",
            "title": "Terminal",
            "app_id": "foot",
            "width": 64,
            "height": 64,
            "scale": 120,
            "bytes": 0,
            "data_base64": ""
        }),
    );
    let mut caps_no_img = full_capabilities();
    caps_no_img.supports_prompt_images = false;
    let (mut svc, handle, mut log, _db_path) = build_service_with_fulcrum(&dir, caps_no_img, fulcrum.sock.clone());
    // Point volatile runtime root at a regular file so write_volatile_capture fails.
    let bad_runtime = dir.0.join("not-a-directory");
    std::fs::write(&bad_runtime, b"x").unwrap();
    svc.set_capture_runtime_dir_for_test(bad_runtime);
    let _ = svc.handle_request(1, false, false, &json!({ "op": "hello", "surface": true }), &mut log);

    // Establish an existing thread with its own Wayland capture socket first.
    let send1 = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "hello", "project": project.to_string_lossy() }),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = send1["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-vol-fail", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // Send a follow-up with an attached window share on the non-image harness.
    // Volatile file creation fails -> Lever delivers a not-delivered notice and
    // must drop the thread's cached capture baseline so capture_window does not
    // later claim "unchanged" for pixels the Model never received.
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    let _ = handle.take_calls();
    let (send2_opt, _, _) = request_with_capture(
        &mut svc,
        2,
        false,
        false,
        &json!({
            "op": "send",
            "thread": tid,
            "text": "check 0x1",
            "shares": [{ "kind": "window", "target": "0x1", "scope": "once" }]
        }),
        &mut log,
    );
    let send2 = send2_opt.unwrap();
    assert_eq!(send2["reply"], "sent", "{send2}");
    let prompt_calls = handle.take_calls();
    assert!(
        prompt_calls.iter().any(|c| matches!(
            c,
            RecordedCall::SendPrompt { context: Some(ctx), .. }
                if ctx.contains("could not be written to volatile capture storage and was not delivered")
        )),
        "expected not-delivered volatile fallback note: {prompt_calls:?}"
    );

    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    let (cap_opt, _, _) = request_with_capture(
        &mut svc,
        3,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "capture_window",
            "arguments": { "id": "0x1" }
        }),
        &mut log,
    );
    let cap = cap_opt.unwrap();
    assert_eq!(
        cap["image"]["mime_type"], "image/png",
        "after volatile image delivery failed, capture_window must send an image instead of unchanged: {cap}"
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn prompt_completion_cancels_parked_in_turn_wait() {
    let dir = TempDir::new();
    let project = dir.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (mut svc, handle, mut log, _db_path) = build_service(&dir, full_capabilities(), None);

    let send_out = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "wait for process", "project": project.to_string_lossy() }),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = send_out["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-wait-end", "ask-first");

    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    let wait_peer_id = 77;
    let wait_out = svc.handle_request(
        wait_peer_id,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": {
                "on": "process_exited",
                "timeout_ms": 60_000
            }
        }),
        &mut log,
    );
    assert!(
        wait_out.reply.is_none(),
        "event wait must park asynchronously: {:?}",
        wait_out.reply
    );

    // The harness finishes the turn while the MCP bridge peer is still open.
    handle.push_events([HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    }]);
    let eff = svc.on_harness_readable(&mut log);

    let mut all_replies = eff.replies;
    all_replies.extend(svc.take_peer_replies());
    let wait_reply = all_replies
        .iter()
        .find(|r| r.peer_id == wait_peer_id)
        .expect("parked wait must receive cancellation reply when prompt finishes");
    assert_eq!(wait_reply.message["ok"], false);
    assert!(
        wait_reply.message["text"].as_str().unwrap_or("").contains("turn ended"),
        "expected turn-ended cancellation text, got: {}",
        wait_reply.message
    );
    let broadcast_msgs: Vec<_> = eff.broadcasts.iter().map(|b| &b.message).collect();
    assert!(
        broadcast_msgs
            .iter()
            .any(|m| m["event"] == "act" && m["kind"] == "wait" && m["state"] == "failed"),
        "expected cancelled wait act broadcast, got: {broadcast_msgs:?}"
    );
    // No lingering parked wait should keep the thread's idle timer blocked.
    let wake = svc.on_wake(&mut log);
    assert!(
        !wake.replies.iter().any(|r| r.peer_id == wait_peer_id),
        "wait must already be removed after prompt completion"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn approved_draw_wait_peer_disconnect_replies_to_surviving_peer_in_both_orders() {
    let dir = TempDir::new();
    let project = dir.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let surface_peer = 10;
    let _ = svc.handle_request(
        surface_peer,
        false,
        false,
        &json!({ "op": "hello", "surface": true }),
        &mut log,
    );
    let send_out = svc
        .handle_request(
            surface_peer,
            false,
            false,
            &json!({ "op": "send", "text": "draw wait", "project": project.to_string_lossy() }),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = send_out["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-draw-disc", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // Order 1: MCP bridge peer disconnects while approved draw wait is parked ->
    // surviving shell peer hears its answer was taken, dead MCP peer gets none.
    let mcp_peer_1 = 21;
    let shell_peer_1 = 31;
    let wait1 = svc.handle_request(
        mcp_peer_1,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    assert!(wait1.reply.is_none());
    let req_id_1 = wait1
        .broadcasts
        .iter()
        .find_map(|b| {
            (b.message["event"] == "share-request").then(|| b.message["request"].as_str().unwrap().to_string())
        })
        .expect("share-request card for wait 1");

    fulcrum.grant_use(&tid, "0x1", "once");
    fulcrum.state.lock().unwrap().stall_granted_wait = true;
    let ans1 = svc.handle_request(
        shell_peer_1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id_1, "answer": "once" }),
        &mut log,
    );
    assert!(ans1.reply.is_none(), "approved stalled draw wait must park");

    svc.on_peer_gone(mcp_peer_1);
    let replies1 = svc.take_peer_replies();
    assert!(
        !replies1.iter().any(|r| r.peer_id == mcp_peer_1),
        "disconnected MCP peer must not receive a reply"
    );
    // The person's answer was taken before the wait was cancelled: the
    // surviving shell hears so, and keeps the grant it made (#613).
    let shell_reply = replies1
        .iter()
        .find(|r| r.peer_id == shell_peer_1)
        .expect("surviving shell peer must receive a reply");
    assert_eq!(shell_reply.message["reply"], "ok", "{}", shell_reply.message);

    // Revoke use grant so wait 2 pauses on a fresh share card.
    fulcrum.state.lock().unwrap().use_grants.clear();
    fulcrum.state.lock().unwrap().stall_granted_wait = false;

    // Order 2: shell peer disconnects while approved draw wait is parked ->
    // surviving MCP peer receives `ok: false` reply, dead shell peer gets none.
    let mcp_peer_2 = 22;
    let shell_peer_2 = 32;
    let wait2 = svc.handle_request(
        mcp_peer_2,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    assert!(wait2.reply.is_none());
    let req_id_2 = wait2
        .broadcasts
        .iter()
        .find_map(|b| {
            (b.message["event"] == "share-request").then(|| b.message["request"].as_str().unwrap().to_string())
        })
        .expect("share-request card for wait 2");

    fulcrum.grant_use(&tid, "0x1", "once");
    fulcrum.state.lock().unwrap().stall_granted_wait = true;
    let ans2 = svc.handle_request(
        shell_peer_2,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id_2, "answer": "once" }),
        &mut log,
    );
    assert!(ans2.reply.is_none(), "second approved stalled draw wait must park");

    svc.on_peer_gone(shell_peer_2);
    let replies2 = svc.take_peer_replies();
    assert!(
        !replies2.iter().any(|r| r.peer_id == shell_peer_2),
        "disconnected shell peer must not receive a reply"
    );
    let mcp_reply = replies2
        .iter()
        .find(|r| r.peer_id == mcp_peer_2)
        .expect("surviving MCP peer must receive cancellation reply");
    assert_eq!(mcp_reply.message["ok"], false);

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn draw_wait_enforces_eight_wait_limit_before_socket_allocation() {
    let dir = TempDir::new();
    let project = dir.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let surface_peer = 10;
    let _ = svc.handle_request(
        surface_peer,
        false,
        false,
        &json!({ "op": "hello", "surface": true }),
        &mut log,
    );
    let send_out = svc
        .handle_request(
            surface_peer,
            false,
            false,
            &json!({ "op": "send", "text": "mixed waits", "project": project.to_string_lossy() }),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = send_out["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-wait-cap", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    // Pause one draw wait on an inline share card BEFORE filling the 8 active slots,
    // so we can verify the `answer-share` entry point enforces the limit too.
    let paused_draw_peer = 90;
    let paused = svc.handle_request(
        paused_draw_peer,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    assert!(paused.reply.is_none());
    let req_id = paused
        .broadcasts
        .iter()
        .find_map(|b| {
            (b.message["event"] == "share-request").then(|| b.message["request"].as_str().unwrap().to_string())
        })
        .expect("share-request card");

    // Fill 8 active mixed waits: 7 event waits + 1 parked draw wait.
    fulcrum.grant_use(&tid, "0x1", "allowance");
    fulcrum.state.lock().unwrap().stall_granted_wait = true;
    for i in 0..7u64 {
        let out = svc.handle_request(
            100 + i,
            false,
            true,
            &json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session_tok,
                "tool": "wait",
                "arguments": { "on": "process_exited", "timeout_ms": 60_000 }
            }),
            &mut log,
        );
        assert!(out.reply.is_none());
    }
    let eighth = svc.handle_request(
        107,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    assert!(eighth.reply.is_none(), "8th mixed wait (draw) must be allowed");

    let sockets_before = fulcrum.state.lock().unwrap().created_thread_sockets.len();
    let inputs_before = fulcrum.input_requests().len();

    // 9th mixed wait via direct `wait(id)` must be refused before socket/op allocation.
    let ninth = svc.handle_request(
        108,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    let ninth_reply = ninth.reply.expect("9th wait must fail synchronously");
    assert_eq!(ninth_reply["ok"], false);
    assert!(
        ninth_reply["text"].as_str().unwrap_or("").contains("Too many waits"),
        "expected limit error, got: {ninth_reply}"
    );
    assert_eq!(
        fulcrum.state.lock().unwrap().created_thread_sockets.len(),
        sockets_before
    );
    assert_eq!(fulcrum.input_requests().len(), inputs_before);

    // Answering the earlier share card while 8 waits are active must also enforce the limit
    // before touching Fulcrum.
    let ans = svc.handle_request(
        surface_peer,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "allowance" }),
        &mut log,
    );
    assert_eq!(ans.reply.unwrap()["reply"], "ok");
    let mcp_replies = svc.take_peer_replies();
    let paused_reply = mcp_replies
        .iter()
        .find(|r| r.peer_id == paused_draw_peer)
        .expect("MCP peer must receive limit refusal");
    assert_eq!(paused_reply.message["ok"], false);
    assert!(
        paused_reply.message["text"]
            .as_str()
            .unwrap_or("")
            .contains("Too many waits")
    );
    assert_eq!(
        fulcrum.state.lock().unwrap().created_thread_sockets.len(),
        sockets_before
    );
    assert_eq!(fulcrum.input_requests().len(), inputs_before);

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn parked_alias_draw_wait_does_not_destroy_reused_ephemeral_id_after_reconnect() {
    let dir = TempDir::new();
    let project = dir.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "foot",
            "title": "shell",
            "width": 800,
            "height": 600,
            "logical_width": 800,
            "logical_height": 600,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="
        }),
    );
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // Bind a use share ONLY under the pending alias so `wait(id="0x1")` falls
    // back to an ephemeral alias socket on connection #1 and parks.
    fulcrum.grant_use("pending:alias-gen", "0x1", "allowance");
    let (send_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "wait on alias",
            "project": project.to_string_lossy(),
            "shares": [{ "kind": "use_window", "scope": "allowance", "target": "0x1", "share_thread": "pending:alias-gen" }]
        }),
        &mut log,
    );
    let tid = send_reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-alias-gen", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    fulcrum.state.lock().unwrap().stall_granted_wait = true;
    let wait1 = svc.handle_request(
        50,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    assert!(wait1.reply.is_none(), "alias draw wait must park on connection #1");

    // Force manager reconnect (keeping socket path so Lever reconnects on conn #2
    // with fresh Wayland object IDs).
    fulcrum.state.lock().unwrap().drop_keep_socket_on_next_refresh = true;
    let _ = svc.handle_request(
        51,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    // Start a second parked alias draw wait on connection #2 so conn #2 allocates
    // fresh thread & ephemeral socket IDs (reusing the low Wayland object IDs).
    let wait2 = svc.handle_request(
        52,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    assert!(
        wait2.reply.is_none(),
        "second alias draw wait must park on connection #2"
    );

    // Confirm connection #2 reused `conn1_alias_id` for a live thread socket on
    // conn #2, AND allocated its own ephemeral alias socket `conn2_alias_id`.
    let (conn1_alias_id, conn2_alias_id) = {
        let g = fulcrum.state.lock().unwrap();
        let c1 = g
            .created_thread_sockets
            .iter()
            .find(|(seq, _, key)| *seq == 1 && key == "pending:alias-gen")
            .map(|(_, id, _)| *id)
            .expect("conn #1 ephemeral alias socket");
        let c2 = g
            .created_thread_sockets
            .iter()
            .find(|(seq, _, key)| *seq == 2 && key == "pending:alias-gen")
            .map(|(_, id, _)| *id)
            .expect("conn #2 ephemeral alias socket");
        assert!(
            g.created_thread_sockets
                .iter()
                .any(|(seq, id, _)| *seq == 2 && *id == c1),
            "conn #2 must reuse conn #1's object ID {c1} for a live socket so generation gating is exercised: {:?}",
            g.created_thread_sockets
        );
        (c1, c2)
    };

    // Disconnect peer 50 (the connection #1 wait ONLY). Its cleanup must NOT
    // destroy connection #2's active socket that reused `conn1_alias_id`!
    svc.on_peer_gone(50);
    // Trigger one small manager roundtrip so any erroneously queued Destroy on
    // conn #2 would be observed before asserting.
    let _ = svc.handle_request(
        53,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(
        !fulcrum
            .state
            .lock()
            .unwrap()
            .destroyed_thread_sockets
            .contains(&(2, conn1_alias_id)),
        "cancelling conn #1's stale alias wait must NOT destroy conn #2's reused socket ID {conn1_alias_id}"
    );

    // Disconnecting peer 52 (the conn #2 wait itself) DOES destroy conn #2's socket.
    svc.on_peer_gone(52);
    let _ = svc.handle_request(
        54,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "tool": "desktop_context",
            "arguments": {}
        }),
        &mut log,
    );
    assert!(
        fulcrum
            .state
            .lock()
            .unwrap()
            .destroyed_thread_sockets
            .contains(&(2, conn2_alias_id)),
        "cancelling conn #2's own alias wait must destroy conn #2's ephemeral socket"
    );

    svc.shutdown(&mut log).unwrap();
}

/// What `waits` says of a thread's one wait, held or not.
fn first_wait_held(svc: &mut Service, log: &mut Log) -> serde_json::Value {
    let out = svc.handle_request(1, false, false, &json!({ "op": "waits" }), log);
    let reply = out.reply.unwrap();
    assert_eq!(reply["reply"], "waits", "{reply}");
    reply["waits"][0]
        .get("held")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

#[test]
fn a_message_with_a_capture_lifts_a_stops_hold_once_it_goes_and_not_when_its_capture_fails() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_display_capture(
        "Virtual-1",
        json!({
            "reply": "capture",
            "kind": "display",
            "name": "Virtual-1",
            "width": 1920,
            "height": 1080,
            "scale": 120,
            "mime": "image/png",
            "bytes": 67,
            "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
        }),
    );
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    // A thread, with a turn done.
    let out = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-wait-1", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    // A wait the thread set, as Lever keeps it.
    Store::open(&db_path, unix_now())
        .unwrap()
        .insert_wait(&crowbar_lever::store::WaitRecord {
            id: "w-0123456789ab".into(),
            thread_id: tid.clone(),
            kind: "time".into(),
            spec: r#"{"every":3600}"#.into(),
            what: "Every hour".into(),
            repeat: true,
            held: None,
            held_at: None,
            lifted_at: None,
            next_at: Some(unix_now() + 3600),
            pending: None,
            fired: Vec::new(),
            turns: 0,
            created_at: unix_now(),
        })
        .unwrap();

    // The person stops the thread: its wait is held.
    let out = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(out.reply.unwrap()["reply"], "ok");
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");

    // A message whose capture fails never goes, and lifts nothing.
    fulcrum.grant_visual(&tid, "display", "NOPE-9", "once");
    let (reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send", "thread": tid, "text": "look at this",
            "shares": [{ "kind": "display", "scope": "once", "target": "NOPE-9" }]
        }),
        &mut log,
    );
    assert_eq!(reply.unwrap()["reply"], "error");
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");

    // One whose capture is still being taken has not gone: the hold stays.
    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let out = svc.handle_request(
        1,
        false,
        false,
        &json!({
            "op": "send", "thread": tid, "text": "look at the screen",
            "shares": [{ "kind": "display", "scope": "once", "target": "Virtual-1" }]
        }),
        &mut log,
    );
    assert!(out.reply.is_none(), "the reply waits on the capture");
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");

    // It goes with its capture: the hold lifts.
    let eff = wait_capture(&mut svc, &mut log);
    let sent = eff.replies.iter().find(|r| r.peer_id == 1).expect("the send's reply");
    assert_eq!(sent.message["reply"], "sent", "{}", sent.message);
    assert!(
        eff.broadcasts
            .iter()
            .any(|b| b.message["event"] == "wait" && b.message["state"] == "waiting"),
        "the lift is told"
    );
    assert_eq!(first_wait_held(&mut svc, &mut log), serde_json::Value::Null);

    svc.shutdown(&mut log).unwrap();
    drop(fulcrum);
}

#[test]
fn a_wait_left_on_an_archived_thread_ends_and_starts_nothing() {
    let dir = TempDir::new();
    let db_path = dir.0.join("lever.db");
    // As a Lever that stopped after archiving a thread, before ending its
    // waits, left them: a wait due now on an archived thread.
    {
        let store = Store::open(&db_path, unix_now()).unwrap();
        let now = unix_now();
        store
            .begin_turn(
                "t-0123456789ab",
                Some(crowbar_lever::store::NewThread {
                    title: "Archived",
                    cwd: "/tmp",
                    harness_instance: None,
                    harness_name: Some("Fake"),
                    mode: "ask-first",
                }),
                "hello",
                None,
                None,
                now - 100,
            )
            .unwrap();
        store.finish_turn("t-0123456789ab", 1, "done", None, now - 90).unwrap();
        store
            .insert_wait(&crowbar_lever::store::WaitRecord {
                id: "w-0123456789ab".into(),
                thread_id: "t-0123456789ab".into(),
                kind: "time".into(),
                spec: r#"{"every":null}"#.into(),
                what: "At a time".into(),
                repeat: false,
                held: None,
                held_at: None,
                lifted_at: None,
                next_at: Some(now - 10),
                pending: None,
                fired: Vec::new(),
                turns: 0,
                created_at: now - 95,
            })
            .unwrap();
        store.archive_thread("t-0123456789ab", true).unwrap();
        store.close().unwrap();
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let woke = svc.on_wake(&mut log);
    assert!(
        woke.broadcasts
            .iter()
            .any(|b| b.message["event"] == "wait" && b.message["state"] == "ended"),
        "the wait ends"
    );
    assert_eq!(handle.spawns(), 0, "no harness starts for an archived thread");
    let out = svc.handle_request(1, false, false, &json!({ "op": "waits" }), &mut log);
    assert_eq!(out.reply.unwrap()["waits"], json!([]));
    // And Lever does not wake at once again for it.
    svc.on_wake(&mut log);
    assert_ne!(svc.poll_timeout_ms(), 0, "Lever spins on an archived thread's wait");
}

#[test]
fn a_cancelled_capture_send_leaves_nothing_a_threads_message_could_lift_a_stop_with() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_display_capture(
        "Virtual-1",
        json!({
            "reply": "capture", "kind": "display", "name": "Virtual-1", "width": 1920, "height": 1080,
            "scale": 120, "mime": "image/png", "bytes": 67,
            "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
        }),
    );
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let out = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-wait-2", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    Store::open(&db_path, unix_now())
        .unwrap()
        .insert_wait(&crowbar_lever::store::WaitRecord {
            id: "w-0123456789ac".into(),
            thread_id: tid.clone(),
            kind: "time".into(),
            spec: r#"{"every":3600}"#.into(),
            what: "Every hour".into(),
            repeat: true,
            held: None,
            held_at: None,
            lifted_at: None,
            next_at: Some(unix_now() + 3600),
            pending: None,
            fired: Vec::new(),
            turns: 0,
            created_at: unix_now(),
        })
        .unwrap();
    svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");

    // The person sends a message with a capture, and their connection
    // closes while it is taken: it never goes.
    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let send = json!({
        "op": "send", "thread": tid, "text": "look at the screen",
        "shares": [{ "kind": "display", "scope": "once", "target": "Virtual-1" }]
    });
    assert!(svc.handle_request(1, false, false, &send, &mut log).reply.is_none());
    svc.on_peer_gone(1);
    let _ = wait_capture(&mut svc, &mut log);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");

    // A message with a capture from inside a thread (a sender Lever cannot
    // tell from one) goes, and lifts nothing.
    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let from_thread = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let out = svc.handle_request_from(2, false, false, Some(from_thread), &send, &mut log);
    assert!(out.reply.is_none(), "the reply waits on the capture");
    let eff = wait_capture(&mut svc, &mut log);
    let sent = eff.replies.iter().find(|r| r.peer_id == 2).expect("the send's reply");
    assert_eq!(sent.message["reply"], "sent", "{}", sent.message);
    assert_eq!(
        first_wait_held(&mut svc, &mut log),
        "stop",
        "a thread lifted the person's Stop"
    );

    svc.shutdown(&mut log).unwrap();
    drop(fulcrum);
}

#[test]
fn a_stop_outlasts_a_restart_and_a_thread_sets_no_wait_until_the_persons_message() {
    let dir = TempDir::new();
    let db_path = dir.0.join("lever.db");
    // A Lever that stopped after the person stopped a thread.
    {
        let store = Store::open(&db_path, unix_now()).unwrap();
        let now = unix_now();
        store
            .begin_turn(
                "t-0123456789ad",
                Some(crowbar_lever::store::NewThread {
                    title: "Stopped",
                    cwd: "/tmp",
                    harness_instance: None,
                    harness_name: Some("Fake"),
                    mode: "full-access",
                }),
                "hello",
                None,
                None,
                now - 100,
            )
            .unwrap();
        store
            .finish_turn("t-0123456789ad", 1, "stopped", None, now - 90)
            .unwrap();
        store.set_waits_stopped(Some("t-0123456789ad"), true).unwrap();
        store.close().unwrap();
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    svc.on_wake(&mut log);

    // A message from inside the thread, which lifts nothing, starts a turn.
    let from_thread = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let out = svc.handle_request_from(
        2,
        true,
        false,
        Some(from_thread),
        &json!({ "op": "send", "thread": "t-0123456789ad", "text": "set it again" }),
        &mut log,
    );
    assert_eq!(out.reply.unwrap()["reply"], "sent");
    drive_init_and_session(&mut svc, &handle, &mut log, "t-0123456789ad", "s-stop-1", "full-access");
    let servers = handle.mcp_servers_for("t-0123456789ad");
    let env = |key: &str| servers[0].env.iter().find(|(k, _)| k == key).unwrap().1.clone();
    let call = json!({
        "op": "mcp-call",
        "auth": env(crowbar_lever::mcp::ENV_MCP_AUTH),
        "session": env(crowbar_lever::mcp::ENV_MCP_SESSION),
        "tool": "set_wait",
        "arguments": { "on": "time", "in_minutes": 600 }
    });

    // That turn sets no wait: the person's Stop still holds.
    let reply = svc.handle_request(9, false, true, &call, &mut log).reply.unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["text"].as_str().unwrap().contains("stopped"), "{reply}");
}

/// A desktop with one GTK-like app window, "Notes", on a display at twice
/// the pixels, and one of an app not on the accessibility bus.
fn tree_snapshot() -> serde_json::Value {
    json!({
        "reply": "snapshot",
        "workspace": 1,
        "active": "0x3",
        "locked": false,
        "pointer_display": "DP-2",
        "windows": [
            {
                "id": "0x3",
                "app_id": "org.example.Notes",
                "title": "Notes",
                "workspace": 1,
                "display": "DP-2",
                "mode": "floating",
                "rect": { "x": 100, "y": 100, "width": 400, "height": 300 },
                "attention": false
            },
            {
                "id": "0x4",
                "app_id": "foot",
                "title": "shell",
                "workspace": 1,
                "display": "DP-2",
                "mode": "floating",
                "rect": { "x": 600, "y": 100, "width": 400, "height": 300 },
                "attention": false
            }
        ],
        "displays": [
            { "name": "DP-2", "width": 2560, "height": 1600, "x": 0, "y": 0, "scale": 240 }
        ]
    })
}

/// What the accessibility bus holds in the tree tests: the process the fake
/// Fulcrum says owns "Notes" (4242), with that window, a button, and a field.
fn tree_bus() -> crowbar_lever::tree::bridge::StaticBus {
    use crowbar_lever::tree::{
        bridge::{RawNode, StaticBus},
        vocab::{AtspiStates, atspi_state as st},
    };
    let key = |path: &str| (":1.5".to_string(), path.to_string());
    let shown = |more: &[u32]| {
        let mut bits = vec![st::SHOWING, st::VISIBLE, st::SENSITIVE];
        bits.extend_from_slice(more);
        AtspiStates::of(&bits)
    };
    let mut bus = StaticBus::default();
    bus.apps.push((key("/root"), 4242));
    bus.nodes.insert(
        key("/root"),
        RawNode {
            role: 75,
            name: "notes".into(),
            children: vec![key("/w")],
            ..RawNode::default()
        },
    );
    bus.nodes.insert(
        key("/w"),
        RawNode {
            role: 23,
            name: "Notes".into(),
            states: shown(&[]),
            extents: Some((0, 0, 400, 300)),
            children: vec![key("/w/save"), key("/w/field")],
            ..RawNode::default()
        },
    );
    bus.nodes.insert(
        key("/w/save"),
        RawNode {
            role: 43,
            name: "Save TREE_SECRET_LABEL".into(),
            states: shown(&[st::FOCUSABLE]),
            extents: Some((30, 79, 120, 34)),
            actions: vec!["click".into()],
            ..RawNode::default()
        },
    );
    bus.nodes.insert(
        key("/w/field"),
        RawNode {
            role: 61,
            states: shown(&[st::FOCUSABLE, st::EDITABLE]),
            extents: Some((30, 119, 240, 34)),
            actions: vec!["activate".into()],
            text: Some("TREE_SECRET_VALUE".into()),
            editable_text: true,
            ..RawNode::default()
        },
    );
    bus
}

#[test]
fn read_tree_pauses_on_a_share_card_gives_controls_in_capture_pixels_takes_no_act_and_keeps_text_out_of_sqlite() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = tree_snapshot();
    let (mut svc, handle, mut log, db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let bus = tree_bus();
    svc.set_tree_bus(Box::new(move |_events| {
        Ok(Box::new(bus.clone()) as Box<dyn crowbar_lever::tree::bridge::Bus + Send>)
    }));

    let send = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "find Save" }), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-tree-1", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);

    // 1. With no share, the call pauses on a share card for the window.
    let call = svc.handle_request(
        90,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "read_tree", "arguments": { "id": "0x3" }
        }),
        &mut log,
    );
    assert!(call.reply.is_none(), "read_tree waits on the share card");
    let card = call
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("inline share card");
    assert_eq!(card.message["kind"], "window");
    assert_eq!(card.message["target"], "0x3");
    let req_id = card.message["request"].as_str().unwrap().to_string();

    // 2. Shared to look at, and answered: the tree, read through Lever's own
    //    bridge from the bus, in the pixels of a capture at 2x.
    fulcrum.grant_visual(&tid, "window", "0x3", "allowance");
    let answered = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "allowance" }),
        &mut log,
    );
    let answered = answered.reply.unwrap();
    assert_eq!(answered["reply"], "ok", "{answered}");
    let replies = svc.take_peer_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 90);
    assert_eq!(replies[0].message["ok"], true, "{}", replies[0].message);
    let text = replies[0].message["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("<shared-tree>\n[Controls of window 0x3 (org.example.Notes, \"Notes\")"),
        "{text}"
    );
    assert!(text.contains("pixels of this window's capture (800x600)"), "{text}");
    assert!(
        text.contains("- button \"Save TREE_SECRET_LABEL\" [focusable] at 180,192 (60,158 240x68) acts: click"),
        "{text}"
    );
    assert!(
        text.contains("- text_input = \"TREE_SECRET_VALUE\" [focusable, editable] at 300,272 (60,238 480x68) acts: click, set_value"),
        "{text}"
    );
    assert!(text.contains("This tool takes no act"), "{text}");
    // Reading took no act in the app.
    assert!(fulcrum.input_requests().is_empty());

    // 3. The place the tree gave is one the pointer tools take, with no
    //    capture first: the click lands on the button's center.
    fulcrum.grant_use(&tid, "0x3", "allowance");
    let click = svc.handle_request(
        91,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "click", "arguments": { "id": "0x3", "x": 180, "y": 192 }
        }),
        &mut log,
    );
    assert_eq!(click.reply.unwrap()["ok"], true);
    let reqs = fulcrum.input_requests();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(
        (reqs[0]["op"].as_str(), reqs[0]["x"].as_i64(), reqs[0]["y"].as_i64()),
        (Some("input_click"), Some(90), Some(96))
    );

    // 4. A window whose app is not on the bus says so, and to capture.
    fulcrum.grant_visual(&tid, "window", "0x4", "allowance");
    let foot = svc.handle_request(
        92,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "read_tree", "arguments": { "id": "0x4" }
        }),
        &mut log,
    );
    let foot = foot.reply.expect("answered at once");
    assert_eq!(foot["ok"], false);
    let msg = foot["text"].as_str().unwrap();
    assert!(
        msg.contains("not on the accessibility bus") && msg.contains("capture"),
        "{msg}"
    );

    // 5. The harness's record of the call, echoing the tree, keeps no control
    //    text in SQLite: only the share's metadata.
    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-tree-1".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("crowbar_read_tree".into()),
        state: Some("done".into()),
        detail: Some(text.clone()),
    });
    let _ = svc.on_harness_readable(&mut log);
    let store = Store::open(&db, 1000).unwrap();
    let rec = store.get_thread(&tid).unwrap().unwrap();
    let acts: Vec<_> = rec.turns[0].acts.iter().filter(|a| a.detail.is_some()).collect();
    let tree_act = acts
        .iter()
        .find(|a| a.detail.as_deref().is_some_and(|d| d.contains("text/plain;tree")))
        .unwrap_or_else(|| panic!("the tree read's act: {acts:?}"));
    let detail = tree_act.detail.as_deref().unwrap();
    assert!(
        !detail.contains("TREE_SECRET"),
        "control text leaked to the database: {detail}"
    );
    for act in &rec.turns[0].acts {
        assert!(
            !act.detail.as_deref().unwrap_or("").contains("TREE_SECRET"),
            "control text leaked to the database: {act:?}"
        );
    }
    let audit: serde_json::Value = serde_json::from_str(detail).unwrap();
    assert_eq!(audit["target"], "0x3");
    assert_eq!(audit["app_id"], "org.example.Notes");
    assert_eq!(audit["mime"], "text/plain;tree;controls=3");

    svc.shutdown(&mut log).unwrap();
}

/// The card the person answered while it waited shows what they chose, and
/// the shell is told the answer was taken, though the read it let through
/// failed: the shell then keeps the allowance the person made (issue #613).
#[test]
fn an_allowance_answered_on_a_waiting_card_holds_when_the_read_it_let_through_fails() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = tree_snapshot();
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let bus = tree_bus();
    svc.set_tree_bus(Box::new(move |_events| {
        Ok(Box::new(bus.clone()) as Box<dyn crowbar_lever::tree::bridge::Bus + Send>)
    }));
    let send = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "read foot" }), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-tree-613", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);

    // The window's app is not on the accessibility bus, so the read the
    // answer lets through fails.
    let call = svc.handle_request(
        93,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "read_tree", "arguments": { "id": "0x4" }
        }),
        &mut log,
    );
    assert!(call.reply.is_none(), "read_tree waits on the share card");
    let req_id = call
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("inline share card")
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();

    fulcrum.grant_visual(&tid, "window", "0x4", "allowance");
    let answered = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "allowance" }),
        &mut log,
    );
    let reply = answered.reply.clone().unwrap();
    assert_eq!(reply["reply"], "ok", "the person's answer was taken: {reply}");
    let card = answered
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("the card's new state");
    assert_eq!(card.message["state"], "answered", "{}", card.message);
    assert_eq!(card.message["answer"], "allowance", "{}", card.message);
    // The harness hears why the read failed.
    let replies = svc.take_peer_replies();
    let tool = replies
        .iter()
        .find(|r| r.peer_id == 93)
        .expect("the tool call's result");
    assert_eq!(tool.message["ok"], false, "{}", tool.message);
    assert!(
        tool.message["text"]
            .as_str()
            .unwrap()
            .contains("not on the accessibility bus"),
        "{}",
        tool.message
    );

    // The allowance holds into the thread's next turn: a capture of the
    // window there asks nothing and is taken.
    fulcrum.set_window_capture(
        "0x4",
        json!({
            "reply": "capture", "kind": "window", "id": "0x4", "app_id": "foot", "title": "shell",
            "width": 400, "height": 300, "scale": 240, "mime": "image/png"
        }),
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    let next = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "capture foot" }),
        &mut log,
    );
    assert!(next.reply.is_some(), "the next turn starts");
    let (capture, broadcasts, _) = request_with_capture(
        &mut svc,
        94,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "capture_window", "arguments": { "id": "0x4" }
        }),
        &mut log,
    );
    assert!(
        !broadcasts.iter().any(|b| b.message["event"] == "share-request"),
        "no second card for the allowed window"
    );
    let capture = capture.expect("the capture's result");
    assert_eq!(capture["ok"], true, "{capture}");
    svc.shutdown(&mut log).unwrap();
}

/// A card withdrawn before the person's answer reaches Lever takes no
/// answer: Lever reads nothing with it, says the card no longer waits, and
/// leaves the card withdrawn, so the shell revokes what it granted.
#[test]
fn an_answer_that_crosses_its_cards_withdrawal_reads_nothing_and_leaves_it_withdrawn() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = tree_snapshot();
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let bus = tree_bus();
    svc.set_tree_bus(Box::new(move |_events| {
        Ok(Box::new(bus.clone()) as Box<dyn crowbar_lever::tree::bridge::Bus + Send>)
    }));
    let send = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "find Save" }), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-tree-cross", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);

    let call = svc.handle_request(
        96,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "read_tree", "arguments": { "id": "0x3" }
        }),
        &mut log,
    );
    let req_id = call
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .expect("inline share card")
        .message["request"]
        .as_str()
        .unwrap()
        .to_string();

    // The turn ends and withdraws the card while the person's answer is on
    // its way: the shell granted first, as it does.
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let ended = svc.on_harness_readable(&mut log);
    assert!(
        ended
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "withdrawn"),
        "the turn's end withdraws the card"
    );
    fulcrum.grant_visual(&tid, "window", "0x3", "allowance");
    let reads_before = fulcrum.state.lock().unwrap().tree_reads;

    let late = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "allowance" }),
        &mut log,
    );
    let reply = late.reply.unwrap();
    assert_eq!(reply["code"], "no-request", "{reply}");
    assert_eq!(reply["request"], req_id.as_str(), "{reply}");
    assert!(
        !late
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "share-request" && b.message["state"] == "answered"),
        "a withdrawn card stays withdrawn"
    );
    assert_eq!(
        fulcrum.state.lock().unwrap().tree_reads,
        reads_before,
        "the late answer reads nothing"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn read_tree_gives_nothing_when_the_desktop_locked_as_the_tree_came() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = tree_snapshot();
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let bus = tree_bus();
    svc.set_tree_bus(Box::new(move |_events| {
        Ok(Box::new(bus.clone()) as Box<dyn crowbar_lever::tree::bridge::Bus + Send>)
    }));
    let send = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "find Save" }), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-tree-lock", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_visual(&tid, "window", "0x3", "allowance");
    // Fulcrum serves the read, and the desktop is locked by the time Lever
    // looks again.
    fulcrum.state.lock().unwrap().snapshot["locked"] = json!(true);
    let call = svc.handle_request(
        95,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "read_tree", "arguments": { "id": "0x3" }
        }),
        &mut log,
    );
    let reply = call.reply.expect("answered");
    assert_eq!(reply["ok"], false, "{reply}");
    let text = reply["text"].as_str().unwrap();
    assert!(text.contains("locked") && !text.contains("TREE_SECRET"), "{text}");
    assert_eq!(fulcrum.state.lock().unwrap().tree_reads, 1);

    // A window the thread opened is its own: read while locked too.
    fulcrum.state.lock().unwrap().snapshot["windows"][0]["thread"] = json!(tid);
    let own = svc.handle_request(
        97,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "read_tree", "arguments": { "id": "0x3" }
        }),
        &mut log,
    );
    let own = own.reply.expect("answered");
    assert_eq!(own["ok"], true, "{own}");
    assert!(own["text"].as_str().unwrap().contains("Save TREE_SECRET_LABEL"));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_whole_tree_fulcrum_refuses_is_not_sent_again_and_again() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = tree_snapshot();
    fulcrum.state.lock().unwrap().refuse_tree_commits = true;
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let bus = tree_bus();
    svc.set_tree_bus(Box::new(move |_events| {
        Ok(Box::new(bus.clone()) as Box<dyn crowbar_lever::tree::bridge::Bus + Send>)
    }));
    let send = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "find Save" }), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-tree-refused", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_visual(&tid, "window", "0x3", "allowance");
    // Every whole tree is refused: the read waits its time out, while the
    // bridge gives the tree again only at its next reread, not in a loop.
    let call = svc.handle_request(
        96,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "read_tree", "arguments": { "id": "0x3" }
        }),
        &mut log,
    );
    assert_eq!(call.reply.expect("answered")["ok"], false);
    let commits = fulcrum.state.lock().unwrap().tree_commits;
    assert!((1..=2).contains(&commits), "{commits} whole trees in the read's 6 s");
    svc.shutdown(&mut log).unwrap();
}

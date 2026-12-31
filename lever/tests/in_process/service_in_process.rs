//! Fast in-process `Service` integration tests exercising Lever's core logic
//! directly against `FakeHarness` and real SQLite (`Store`) in milliseconds.

mod access_choice;
mod activity;
mod bridge_reviews;
mod catalog;
mod changes;
mod closing_windows;
mod composer_delegate;
mod conversations;
mod copies;
mod drafts;
mod first_folder;
mod forks;
mod history;
mod idle_windows;
mod moved_work;
pub(super) mod paired_privacy;
mod recordings;
mod retry;
mod review_returns;
mod secrets;
mod streaming;
mod subagent_order;
mod thread_actions;
mod videos;
mod viewed_images;
mod wait_thread;

use crate::common;

use common::fake_harness::{FakeHarnessHandle, FakeSessionDiscoverer, RecordedCall};
use common::{LIMIT, TempDir};
use crowbar_lever::discovery::SessionDiscoverer;
use crowbar_lever::harness::{
    EffortOption, EffortSelector, EffortTarget, ExternalSession, HarnessCapabilities, HarnessCommand, HarnessConfig,
    HarnessEvent, ImportedTurn, ModelCatalog, ModelOption, PromptImage, SessionHistory, SwitchInfo, TurnOutcome,
};
use crowbar_lever::log::Log;
use crowbar_lever::service::{
    DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, RequestOutcome,
    Service, unix_now,
};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::{HarnessKind, TurnState};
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
        kind: HarnessKind::Acp,
    }
}

pub(super) fn full_capabilities() -> HarnessCapabilities {
    HarnessCapabilities {
        supports_modes: true,
        supports_steering: true,
        supports_list_sessions: true,
        supports_load_session: true,
        supports_delete_session: true,
        supports_prompt_images: false,
        supports_prompt_documents: false,
        supports_embedded_context: false,
        supports_resource_links: false,
        holds_prompt_during_subagent_request: true,
        ends_its_own_turns: false,
    }
}

fn build_service(
    dir: &TempDir,
    caps: HarnessCapabilities,
    discoverer: Option<Box<dyn SessionDiscoverer>>,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    build_with_config(dir, caps, discoverer, fake_config())
}

fn build_with_config(
    dir: &TempDir,
    caps: HarnessCapabilities,
    discoverer: Option<Box<dyn SessionDiscoverer>>,
    config: HarnessConfig,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    build_with_stop_timeout(dir, caps, discoverer, config, DEFAULT_STOP_TIMEOUT)
}

fn build_with_stop_timeout(
    dir: &TempDir,
    caps: HarnessCapabilities,
    discoverer: Option<Box<dyn SessionDiscoverer>>,
    config: HarnessConfig,
    stop_timeout: Duration,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    build_with_timeouts(dir, caps, discoverer, config, stop_timeout, DEFAULT_WAKE_QUIET)
}

fn build_with_timeouts(
    dir: &TempDir,
    caps: HarnessCapabilities,
    discoverer: Option<Box<dyn SessionDiscoverer>>,
    config: HarnessConfig,
    stop_timeout: Duration,
    wake_quiet: Duration,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).expect("open real sqlite store");
    let log = Log::open(log_path).expect("open log");
    let handle = FakeHarnessHandle::new(caps);
    let svc = Service::new(
        store,
        Some(config),
        Box::new(handle.factory()),
        discoverer,
        None,
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        stop_timeout,
        wake_quiet,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    (svc, handle, log, db_path)
}

fn latest_author(db: &rusqlite::Connection, thread: &str) -> (u64, bool) {
    db.query_row(
        "SELECT turn_number,from_person FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1",
        [thread],
        |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)),
    )
    .unwrap()
}

fn drive_harness_start(svc: &mut Service, log: &mut Log, thread_id: &str) {
    let deadline = std::time::Instant::now() + LIMIT;
    while !svc
        .harness_poll_fds()
        .iter()
        .any(|fd| fd.key.thread_id() == Some(thread_id))
    {
        assert!(std::time::Instant::now() < deadline, "no harness for {thread_id}");
        svc.on_wake(log);
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(super) fn drive_init_and_session(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    thread_id: &str,
    session_id: &str,
    mode: &str,
) {
    drive_harness_start(svc, log, thread_id);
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

fn wait_for_project_prompt(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread: &str, expected: u64) {
    let deadline = std::time::Instant::now() + LIMIT;
    while !handle.calls().iter().any(|call| {
        matches!(
            call, RecordedCall::SendPrompt {thread_id,turn,..} if thread_id == thread && *turn == expected
        )
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "missing prompt {expected} on {thread}"
        );
        svc.on_wake(log);
        std::thread::sleep(Duration::from_millis(1));
    }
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
    let message = out.broadcasts.iter().find(|b| b.message["event"] == "message").unwrap();
    assert!(message.message.get("sender").is_none(), "{}", message.message);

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
        begins: false,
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

    let steer1 = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "keep it brief" }),
        &mut log,
    );
    let saved = steer1.reply.expect("the reply waits for nothing but the record");
    assert_eq!(
        (&saved["reply"], &saved["state"]),
        (&json!("queued"), &json!("steering"))
    );
    let shown = &steer1.broadcasts.last().expect("the message shows at once").message;
    assert_eq!(
        (&shown["event"], &shown["state"]),
        (&json!("queued"), &json!("steering"))
    );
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
    assert!(effects.replies.is_empty(), "the sender was answered already");
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "steered" && b.message["queued"] == saved["queued"])
    );

    let steer2 = svc.handle_request(
        3,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "second turn queued" }),
        &mut log,
    );
    let second = steer2.reply.unwrap();
    assert_eq!(second["state"], "steering", "{second}");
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
            .broadcasts
            .iter()
            .any(|b| b.message["queued"] == second["queued"] && b.message["state"] == "queued")
    );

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
            launch: None,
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
            launch: None,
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

    let watch = svc
        .handle_request(2, true, false, &json!({ "op": "watch" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(watch["waiting"], json!([tid]));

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
        efforts: Default::default(),
        switches: Default::default(),
        supported: true,
        models: vec![
            ModelOption {
                auto_unavailable: false,
                id: "acme/fast".into(),
                name: "Fast".into(),
                provider: Some(("acme".into(), "Acme".into())),
            },
            ModelOption {
                auto_unavailable: false,
                id: "acme/deep".into(),
                name: "Deep".into(),
                provider: Some(("acme".into(), "Acme".into())),
            },
        ],
        default_model: Some("acme/fast".into()),
        modes: vec!["ask-first".into(), "full-access".into(), "plan".into()],
        forbidden: Vec::new(),
        access_source: None,
        requires_mode: false,
    };
    handle.push_events([
        HarnessEvent::Commands {
            thread_id: None,
            commands: vec![HarnessCommand {
                kind: Default::default(),
                name: "compact".into(),
                description: "Compact thread".into(),
                hint: None,
            }],
        },
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(catalog),
        },
    ]);
    let effects = svc.on_harness_readable(&mut log);
    let reply = effects.replies.iter().find(|r| r.peer_id == 1).unwrap();
    assert_eq!(reply.message["reply"], "models");
    assert_eq!(reply.message["models"].as_array().unwrap().len(), 2);
    assert_eq!(reply.message["steering"], true);

    let cmds = svc
        .handle_request(2, true, false, &json!({ "op": "commands" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(cmds["known"], true);
    assert_eq!(cmds["commands"][0]["name"], "compact");

    let eff_req = svc.handle_request(
        3,
        true,
        false,
        &json!({ "op": "efforts", "model": "acme/deep" }),
        &mut log,
    );
    assert!(eff_req.reply.is_none());
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(common::home_dir(), "acme/deep"),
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

    let listed = svc
        .handle_request(2, true, false, &json!({ "op": "list" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(listed["threads"][0]["working"], false);
    assert_eq!(listed["threads"][0]["state"], "done");

    let timeout = svc.poll_timeout_ms();
    assert!(timeout > 0 && timeout <= 250, "expected retry timeout, got {timeout}");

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
fn a_stop_or_disconnect_during_the_first_folder_check_leaves_no_turn_to_run() {
    for stop in [true, false] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let folder = dir.0.join("Book");
        std::fs::create_dir(&folder).unwrap();
        let open = json!({"op":"open-project","path":folder});
        assert!(svc.handle_request(1, true, false, &open, &mut log).reply.is_none());
        let project = project_reply(&mut svc, &mut log, 1)["project"].clone();
        assert!(project.is_string());
        let before = svc.wait_poll_fds().len();
        let start = json!({"op":"send","text":"read","cwd":folder,"project":project});
        assert!(svc.handle_request(1, false, false, &start, &mut log).reply.is_none());
        assert!(svc.wait_poll_fds().len() > before);
        if stop {
            let all = svc.handle_request(2, false, false, &json!({"op":"stop-all"}), &mut log);
            assert_eq!(all.reply.unwrap()["reply"], "ok");
            let replies = svc.take_peer_replies();
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].peer_id, 1);
            assert_eq!(replies[0].message["code"], "refused");
        } else {
            svc.on_peer_gone(1);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while svc.wait_poll_fds().len() > before {
            let effects = svc.on_wake(&mut log);
            assert!(effects.replies.is_empty());
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let list = svc.handle_request(2, true, false, &json!({"op":"list"}), &mut log);
        assert_eq!(list.reply.unwrap()["threads"], json!([]));
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn a_missing_or_replaced_project_cannot_move_a_thread_or_retire_its_session() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = rusqlite::Connection::open(path).unwrap();
    let parent = dir.0.join("Projects");
    let saved = parent.join("Book");
    std::fs::create_dir_all(&saved).unwrap();
    let opened = svc.handle_request(1, true, false, &json!({"op":"open-project","path":saved}), &mut log);
    assert!(opened.reply.is_none());
    let project = project_reply(&mut svc, &mut log, 1);
    assert_eq!(project["reply"], "project-saved");
    let sent = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"send","text":"keep","cwd":dir.0}),
        &mut log,
    );
    let reply = sent.reply.unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let tid = reply["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-original", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    handle.take_calls();
    std::fs::rename(&saved, dir.0.join("original")).unwrap();
    let elsewhere = dir.0.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    for (redirect, replaced) in [(false, true), (false, false), (true, false), (true, true)] {
        if redirect && !replaced {
            std::fs::remove_dir(&parent).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &parent).unwrap();
        }
        if replaced {
            std::fs::create_dir(&saved).unwrap();
        } else if !redirect {
            std::fs::remove_dir(&saved).unwrap();
        }
        let request = json!({"op":"make-project","thread":tid,"path":saved});
        let reply = svc
            .handle_request(1, true, false, &request, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        assert_eq!(reply["code"], "project-error", "{reply}");
        for request in [
            json!({"op":"make-project","thread":tid,"name":"Book","place":parent}),
            json!({"op":"open-project","path":saved,"create":true}),
            json!({"op":"open-project","path":saved}),
            json!({"op":"add-project-folder","project":project["project"],"path":saved}),
        ] {
            let reply = svc
                .handle_request(1, true, false, &request, &mut log)
                .reply
                .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
            assert_eq!(reply["code"], "project-error", "{request}: {reply}");
        }
        assert_eq!(saved.exists(), replaced);
        for table in ["projects", "project_folders"] {
            let count: i64 = db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 1);
        }
        let row: (String, String, bool) = db
            .query_row(
                "SELECT cwd,harness_session_id,needs_handoff FROM threads WHERE id=?1",
                [&tid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, (dir.0.to_str().unwrap().to_owned(), "s-original".into(), false));
        assert!(handle.take_calls().is_empty());
    }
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

    for path in ["~", "/"] {
        let refused = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"make-project","thread":tid,"path":path}),
                &mut log,
            )
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        assert_eq!(refused["code"], "project-error");
        assert!(handle.take_calls().is_empty());
    }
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
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(moved["reply"], "project-made");
    assert_eq!(moved["created"], true);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::DetachSession { thread_id, .. } if thread_id == &tid
    )));

    let sent2 = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "scaffold files" }),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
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
    wait_for_project_prompt(&mut svc, &handle, &mut log, &tid, 2);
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
        relocated_from: Vec::new(),
        continuation_key: None,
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
                reference: None,
                in_progress: false,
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

    handle.push_events([
        HarnessEvent::SubagentUpdated {
            thread_id: tid.clone(),
            harness_subagent_id: "sub-1".into(),
            title: Some("Worker".into()),
            state: Some("working".into()),
            error: None,
            launch: None,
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
    let saved = steer_out.reply.unwrap();
    assert_eq!(saved["state"], "steering", "{saved}");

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
            .broadcasts
            .iter()
            .any(|b| b.message["queued"] == saved["queued"] && b.message["state"] == "queued")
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
            efforts: Default::default(),
            switches: Default::default(),
            supported: true,
            models: vec![
                ModelOption {
                    auto_unavailable: false,
                    id: "acme/a".into(),
                    name: "A".into(),
                    provider: None,
                },
                ModelOption {
                    auto_unavailable: false,
                    id: "acme/b".into(),
                    name: "B".into(),
                    provider: None,
                },
            ],
            default_model: Some("acme/a".into()),
            modes: vec!["ask-first".into(), "plan".into()],
            forbidden: Vec::new(),
            access_source: None,
            requires_mode: false,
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

    let mode_req = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "set-mode", "thread": tid, "mode": "plan" }),
        &mut log,
    );
    assert!(mode_req.reply.is_none());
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

    handle.set_session_mode("s-1", "full-access");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: Some(ModelCatalog {
            efforts: Default::default(),
            switches: Default::default(),
            supported: true,
            models: vec![ModelOption {
                auto_unavailable: false,
                id: "acme/a".into(),
                name: "A".into(),
                provider: None,
            }],
            default_model: Some("acme/a".into()),
            modes: vec!["full-access".into()],
            forbidden: Vec::new(),
            access_source: None,
            requires_mode: false,
        }),
        current_model: Some("acme/a".into()),
    });
    svc.on_harness_readable(&mut log);

    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SetSessionMode { mode, turn: Some(1), .. } if mode == "ask-first"
    )));
    assert!(
        !calls.iter().any(|c| matches!(c, RecordedCall::SendPrompt { .. })),
        "prompt must not be sent before the session honors ask-first"
    );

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
    queue_fake_context_snapshot(conn, context_id, snap, prev_displays, prev_windows);
    fake_wl_flush(conn);
}

fn queue_fake_context_snapshot(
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
    fake_wl_queue(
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
            fake_wl_queue(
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
        fake_wl_queue(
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
            fake_wl_queue(
                conn,
                context_id,
                crowbar_agent_context_v1::Event::Window {
                    id: id.clone(),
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
            fake_wl_queue(
                conn,
                context_id,
                crowbar_agent_context_v1::Event::WindowMinimized {
                    id,
                    minimized: u32::from(w["minimized"].as_bool().unwrap_or(false)),
                },
            );
        }
    }
    for gone in prev_windows.difference(&next_windows) {
        fake_wl_queue(
            conn,
            context_id,
            crowbar_agent_context_v1::Event::WindowClosed { id: gone.clone() },
        );
    }
    *prev_windows = next_windows;

    fake_wl_queue(conn, context_id, crowbar_agent_context_v1::Event::Done);
}

struct FakeFulcrum {
    sock: PathBuf,
    snapshot: std::sync::Arc<std::sync::Mutex<serde_json::Value>>,
    version: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pushed: std::sync::Arc<std::sync::atomic::AtomicU64>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeFulcrum {
    fn start(dir: &std::path::Path, initial: serde_json::Value) -> Self {
        Self::start_at(dir.join("fulcrum-wl"), initial, None)
    }

    fn start_at(sock: PathBuf, initial: serde_json::Value, thread_socket: Option<PathBuf>) -> Self {
        use fulcrum_wire::protocol::{
            crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_thread_socket_v1},
            wayland::{wl_callback, wl_display, wl_registry},
        };
        use fulcrum_wire::{ArgReader, Connection};
        use std::os::unix::net::UnixListener;
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU64, Ordering},
        };

        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind fake fulcrum wayland socket");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let threads_dir = sock.parent().unwrap().join("fake-threads");
        std::fs::create_dir_all(&threads_dir).expect("create fake threads dir");
        let snapshot = Arc::new(Mutex::new(initial));
        let version = Arc::new(AtomicU64::new(0));
        let pushed = Arc::new(AtomicU64::new(0));
        let watched = Arc::new(AtomicBool::new(false));
        let after_sync = Arc::new(Mutex::new(None::<serde_json::Value>));
        let stop = Arc::new(AtomicBool::new(false));
        let snap_ref = Arc::clone(&snapshot);
        let version_ref = Arc::clone(&version);
        let pushed_ref = Arc::clone(&pushed);
        let watched_ref = Arc::clone(&watched);
        let after_sync_ref = Arc::clone(&after_sync);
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
                        loop {
                            let next = {
                                let mut push_changes = |conn: &mut Connection| {
                                    let wanted = version_ref.load(Ordering::SeqCst);
                                    if context_id == 0 || pushed_ref.load(Ordering::SeqCst) == wanted {
                                        return;
                                    }
                                    let snap = snap_ref.lock().unwrap().clone();
                                    emit_fake_context_snapshot(
                                        conn,
                                        context_id,
                                        &snap,
                                        &mut prev_displays,
                                        &mut prev_windows,
                                    );
                                    pushed_ref.store(wanted, Ordering::SeqCst);
                                };
                                fake_wl_next_idle(&mut conn, &stop_ref, &mut push_changes)
                            };
                            let Some(msg) = next else {
                                break;
                            };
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
                                                    version: crowbar_agent_context_v1::VERSION,
                                                },
                                            );
                                        }
                                        wl_display::Request::Sync { callback } => {
                                            let follow = after_sync_ref.lock().unwrap().take();
                                            match follow {
                                                Some(next) if context_id != 0 => {
                                                    next.clone_into(&mut snap_ref.lock().unwrap());
                                                    fake_wl_queue(
                                                        &mut conn,
                                                        callback.0,
                                                        wl_callback::Event::Done { callback_data: 0 },
                                                    );
                                                    emit_fake_context_snapshot(
                                                        &mut conn,
                                                        context_id,
                                                        &next,
                                                        &mut prev_displays,
                                                        &mut prev_windows,
                                                    );
                                                }
                                                _ => fake_wl_send(
                                                    &mut conn,
                                                    callback.0,
                                                    wl_callback::Event::Done { callback_data: 0 },
                                                ),
                                            }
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
                                        let wanted = version_ref.load(Ordering::SeqCst);
                                        let snap = snap_ref.lock().unwrap().clone();
                                        emit_fake_context_snapshot(
                                            &mut conn,
                                            context_id,
                                            &snap,
                                            &mut prev_displays,
                                            &mut prev_windows,
                                        );
                                        pushed_ref.store(wanted, Ordering::SeqCst);
                                        watched_ref.store(true, Ordering::SeqCst);
                                    }
                                }
                            } else if obj == manager_id {
                                if let Ok(crowbar_agent_manager_v1::Request::CreateThreadSocket { id, .. }) =
                                    crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    next_sock += 1;
                                    let sp = thread_socket.clone().unwrap_or_else(|| {
                                        let sp = threads_dir.join(format!("t-{next_sock}"));
                                        let _ = std::fs::remove_file(&sp);
                                        let _ = UnixListener::bind(&sp);
                                        sp
                                    });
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
                                let wanted = version_ref.load(Ordering::SeqCst);
                                let snap = snap_ref.lock().unwrap().clone();
                                emit_fake_context_snapshot(
                                    &mut conn,
                                    context_id,
                                    &snap,
                                    &mut prev_displays,
                                    &mut prev_windows,
                                );
                                pushed_ref.store(wanted, Ordering::SeqCst);
                            }
                        }
                        watched_ref.store(false, Ordering::SeqCst);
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
            version,
            pushed,
            stop,
            thread: Some(thread),
        }
    }

    fn set_locked(&self, locked: bool) {
        self.snapshot.lock().unwrap()["locked"] = locked.into();
        let sent = self.version.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while self.pushed.load(std::sync::atomic::Ordering::SeqCst) < sent {
            assert!(std::time::Instant::now() < deadline, "the lock state was never sent");
            std::thread::sleep(Duration::from_millis(2));
        }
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

fn drawer_list(svc: &mut Service, log: &mut Log) -> serde_json::Value {
    svc.handle_request(3, false, false, &json!({"op":"list","watch":true}), log)
        .reply
        .unwrap()
}

fn build_service_with_fulcrum(
    dir: &TempDir,
    caps: HarnessCapabilities,
    fulcrum_socket: PathBuf,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    build_harness_with_fulcrum(dir, caps, fulcrum_socket, fake_config())
}

fn build_harness_with_fulcrum(
    dir: &TempDir,
    caps: HarnessCapabilities,
    fulcrum_socket: PathBuf,
    config: HarnessConfig,
) -> (Service, FakeHarnessHandle, Log, PathBuf) {
    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).expect("open real sqlite store");
    let log = Log::open(log_path).expect("open log");
    let handle = FakeHarnessHandle::new(caps);
    let mut svc = Service::new(
        store,
        Some(config),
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

fn capture_ready(svc: &Service, timeout_ms: i32) -> bool {
    let fd = svc
        .capture_worker_fd()
        .expect("capture worker fd must be active for Wayland captures");
    let mut pfd = [libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    let ready = crowbar_lever::sys::poll(&mut pfd, timeout_ms).expect("poll capture worker fd");
    ready > 0 && pfd[0].revents & libc::POLLIN != 0
}

/// Waits for Lever's off-loop `CaptureWorker` wake pipe and drains completed
/// captures through `Service::on_capture_ready`.
fn wait_capture(svc: &mut Service, log: &mut Log) -> crowbar_lever::service::Effects {
    assert!(
        capture_ready(svc, 30_000),
        "timed out waiting for off-loop capture worker"
    );
    svc.on_capture_ready(log)
}

fn until_draw_answers(
    svc: &mut Service,
    peer_id: u64,
    out: crowbar_lever::service::RequestOutcome,
) -> (Option<serde_json::Value>, Vec<crowbar_lever::service::Broadcast>) {
    let (mut reply, mut broadcasts) = (out.reply, out.broadcasts);
    let deadline = std::time::Instant::now() + LIMIT;
    while reply.is_none() && broadcasts.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the wait for a draw got no answer"
        );
        std::thread::sleep(Duration::from_millis(1));
        let woken: crowbar_lever::service::Effects = svc.frames_on_wait_fds_ready().into();
        broadcasts.extend(woken.broadcasts);
        reply = woken
            .replies
            .into_iter()
            .find(|r| r.peer_id == peer_id)
            .map(|r| r.message);
    }
    (reply, broadcasts)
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
    let mut broadcasts = out.broadcasts;
    let mut replies: Vec<crowbar_lever::service::PeerReply> = Vec::new();
    let deadline = std::time::Instant::now() + LIMIT;
    while !capture_ready(svc, 1) && !replies.iter().any(|r| r.peer_id == peer_id) {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for off-loop capture worker"
        );
        let woken: crowbar_lever::service::Effects = svc.frames_on_wait_fds_ready().into();
        broadcasts.extend(woken.broadcasts);
        replies.extend(woken.replies);
    }
    let eff = svc.on_capture_ready(log);
    broadcasts.extend(eff.broadcasts);
    replies.extend(eff.replies);
    let mut my_reply = None;
    let mut other_replies = Vec::new();
    for r in replies {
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

struct ShareFulcrumState {
    root_grants: std::collections::HashSet<String>,
    allowance_checks: Vec<(String, String)>,
    stall_allowances: bool,
    hold_allowances: bool,
    held_allowances: Vec<(u32, bool)>,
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
    /// that thread sees and uses with no share, locked or not (#533).
    owned: std::collections::HashMap<String, String>,
    /// Optional forced error `(code, message)` returned on the next `input_*` op.
    forced_input_error: Option<(String, String)>,
    revoked_threads: Vec<String>,
    ended_turns: Vec<String>,
    asked_to_close: Vec<(String, String)>,
    asked_before_the_end: Vec<(String, String)>,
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
    thread_sockets_outlive_connection: bool,
    hold_refreshes: bool,
    /// When true, granted `crowbar_agent_ops_v1.wait` requests remain unanswered until cancelled.
    stall_granted_wait: bool,
    draw_wait_delay: Duration,
    /// `(manager_conn_seq, obj_id, thread_id)` for every `CreateThreadSocket`.
    created_thread_sockets: Vec<(usize, u32, String)>,
    /// `(manager_conn_seq, obj_id)` for every explicit `crowbar_thread_socket_v1.destroy`.
    destroyed_thread_sockets: Vec<(usize, u32)>,
    /// Trees (#530): the bridge's object on the manager connection (0 when
    /// unbound), the windows whose `watch` waits to be sent, each window's
    /// tree as the bridge gave it (or why it gave none), the changes it is
    /// making, and how many reads the thread sockets took.
    agent_manager: u32,
    thread_asks: Option<String>,
    tree_bridge: u32,
    tree_watch_queue: Vec<String>,
    trees: std::collections::HashMap<String, Result<FakeTree, String>>,
    tree_staged: std::collections::HashMap<u32, (String, Vec<FakeTreeNode>, Vec<u32>)>,
    tree_reads: usize,
    /// When true, every tree commit is refused; each is counted.
    refuse_tree_commits: bool,
    tree_commits: usize,
    recording: recordings::FakeRecordings,
}

#[derive(Clone, Debug)]
struct FakeTree {
    revision: String,
    nodes: Vec<FakeTreeNode>,
    focus: u32,
    commands: String,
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
fn send_fake_tree(conn: &mut fulcrum_wire::Connection, object: u32, tree: Result<FakeTree, String>) {
    use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1;
    match tree {
        Ok(FakeTree {
            nodes,
            focus,
            commands,
            revision,
        }) => {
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
            if !commands.is_empty() {
                fake_wl_send(conn, object, crowbar_agent_tree_v1::Event::Commands { names: commands });
            }
            if !revision.is_empty() {
                fake_wl_send(conn, object, crowbar_agent_tree_v1::Event::Revision { revision });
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
    let _ = conn.stream().shutdown(std::net::Shutdown::Both);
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
    if fake_wl_queue(conn, object, msg) {
        fake_wl_flush(conn);
    }
}

fn fake_wl_queue(conn: &mut fulcrum_wire::Connection, object: u32, msg: impl fulcrum_wire::Encode) -> bool {
    let mut writer = fulcrum_wire::ArgWriter::default();
    let opcode = msg.opcode();
    msg.encode(&mut writer);
    let (bytes, fds) = writer.finish(object, opcode).unwrap();
    conn.queue(bytes, fds).is_ok()
}

fn fake_wl_flush(conn: &mut fulcrum_wire::Connection) {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while let Ok(false) = conn.flush() {
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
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
    let mut ops_version = 0;
    let mut output_globals: HashMap<u32, String> = HashMap::new();
    let mut output_objs: HashMap<u32, String> = HashMap::new();
    let mut toplevel_handles: HashMap<u32, String> = HashMap::new();
    let mut sources: HashMap<u32, (String, String)> = HashMap::new();
    struct FakeCaptureSession {
        kind: String,
        target: String,
        width: u32,
        height: u32,
        last_frame: Option<(u32, u32, u64, Vec<u8>)>,
    }

    let mut sessions: HashMap<u32, FakeCaptureSession> = HashMap::new();
    let mut frames: HashMap<u32, (u32, Option<u32>)> = HashMap::new();
    let mut pools: HashMap<u32, OwnedFd> = HashMap::new();
    let mut buffers: HashMap<u32, u32> = HashMap::new();
    let mut next_server_id = 0xff00_0001u32;
    let pending_trees: std::rc::Rc<std::cell::RefCell<Vec<(u32, String)>>> = std::rc::Rc::default();
    let tree_state = std::sync::Arc::clone(&state);
    let waiting_trees = std::rc::Rc::clone(&pending_trees);
    let recording_state = std::sync::Arc::clone(&state);
    let mut answer_trees = move |c: &mut Connection| {
        recordings::answer_later(c, &recording_state);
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

    let mut recording = recordings::Held::new(std::sync::Arc::clone(&state));
    while let Some(msg) = fake_wl_next_idle(&mut conn, &stop, &mut answer_trees) {
        let mut reader = ArgReader::new(&msg.body, conn.fds());
        let obj = msg.header.object;
        if recording.is_let_go(obj) {
            continue;
        }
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
                                    version: if iface == crowbar_agent_ops_v1::NAME {
                                        crowbar_agent_ops_v1::VERSION
                                    } else {
                                        1
                                    },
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
                    crowbar_agent_ops_v1::NAME => {
                        ops_id = id.id;
                        ops_version = id.version;
                    }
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
                                    let lw = meta.and_then(|v| v["width"].as_u64()).map_or(sess_w, |n| n as u32);
                                    let lh = meta.and_then(|v| v["height"].as_u64()).map_or(sess_h, |n| n as u32);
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
                                    let lw = meta.and_then(|v| v["width"].as_u64()).map_or(sess_w, |n| n as u32);
                                    let lh = meta.and_then(|v| v["height"].as_u64()).map_or(sess_h, |n| n as u32);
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
                    ext_image_copy_capture_frame_v1::Request::DamageBuffer { .. } => {}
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
                "person_only" => crowbar_agent_op_v1::reason::PERSON_ONLY,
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
                req @ (crowbar_agent_ops_v1::Request::Click { .. }
                | crowbar_agent_ops_v1::Request::ActOnTree { .. }) => {
                    let (id, window_id, rec) = match req {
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
                                "op": "input_click", "thread": thread_id, "id": window_id,
                                "x": x, "y": y, "button": btn_str(button), "count": count, "wait_ms": wait_ms,
                            });
                            (id, window_id, rec)
                        }
                        crowbar_agent_ops_v1::Request::ActOnTree {
                            id,
                            window_id,
                            revision,
                            command,
                            node,
                            action,
                            wait_ms,
                        } => {
                            let rec = json!({
                                "op": "act_on_tree", "thread": thread_id, "id": window_id, "revision": revision,
                                "command": command, "node": node, "action": action, "wait_ms": wait_ms,
                            });
                            (id, window_id, rec)
                        }
                        _ => unreachable!(),
                    };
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
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message });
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
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message });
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
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message });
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
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message });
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
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message });
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::Wait { id, window_id, wait_ms } => {
                    let delay = state.lock().unwrap().draw_wait_delay;
                    std::thread::sleep(delay);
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
                            fake_wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Refused { reason, message });
                        }
                    }
                }
                crowbar_agent_ops_v1::Request::ReadTree { id, window_id } => {
                    use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1;
                    let (locked, seen, tree) = {
                        let mut g = state.lock().unwrap();
                        g.tree_reads += 1;
                        let seen = g.owns(thread_id, &window_id)
                            || g.visual_grants.contains_key(&(
                                thread_id.to_string(),
                                "window".to_string(),
                                window_id.clone(),
                            ))
                            || g.use_grants.contains_key(&(thread_id.to_string(), window_id.clone()));
                        (
                            g.locked && !g.owns(thread_id, &window_id),
                            seen,
                            g.trees.get(&window_id).cloned(),
                        )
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
                    } else if let Some(mut tree) = tree {
                        if ops_version < 5
                            && let Ok(tree) = &mut tree
                        {
                            tree.revision.clear();
                        }
                        if ops_version < 3
                            && let Ok(tree) = &mut tree
                        {
                            tree.commands.clear();
                        }
                        send_fake_tree(&mut conn, id.0, tree);
                    } else {
                        state.lock().unwrap().tree_watch_queue.push(window_id.clone());
                        pending_trees.borrow_mut().push((id.0, window_id));
                    }
                }
                request @ crowbar_agent_ops_v1::Request::Record { .. } => recording.ask(&mut conn, thread_id, request),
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
        Self::with_manager(
            dir,
            fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_manager_v1::VERSION,
        )
    }

    fn with_manager(dir: &std::path::Path, version: u32) -> Self {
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
            root_grants: Default::default(),
            allowance_checks: Vec::new(),
            stall_allowances: false,
            hold_allowances: false,
            held_allowances: Vec::new(),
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
            asked_to_close: Vec::new(),
            asked_before_the_end: Vec::new(),
            read_calls: Vec::new(),
            input_requests: Vec::new(),
            agent_clipboard_thread: None,
            lock_on_clipboard_read: false,
            drop_on_next_refresh: false,
            drop_keep_socket_on_next_refresh: false,
            thread_sockets_outlive_connection: false,
            hold_refreshes: false,
            stall_granted_wait: false,
            draw_wait_delay: Duration::ZERO,
            created_thread_sockets: Vec::new(),
            destroyed_thread_sockets: Vec::new(),
            agent_manager: 0,
            thread_asks: None,
            tree_bridge: 0,
            tree_watch_queue: Vec::new(),
            trees: std::collections::HashMap::new(),
            tree_staged: std::collections::HashMap::new(),
            tree_reads: 0,
            refuse_tree_commits: false,
            tree_commits: 0,
            recording: Default::default(),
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
            let mut kept_listeners = Vec::new();
            let close_listener = |(sp, s_stop, jh): (PathBuf, Arc<AtomicBool>, std::thread::JoinHandle<()>)| {
                s_stop.store(true, Ordering::Relaxed);
                let _ = std::os::unix::net::UnixStream::connect(&sp);
                let _ = jh.join();
                let _ = std::fs::remove_file(&sp);
            };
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
                                if g.agent_manager != 0 && !g.hold_allowances && !g.held_allowances.is_empty() {
                                    let manager = g.agent_manager;
                                    for (serial, allowed) in std::mem::take(&mut g.held_allowances) {
                                        fake_wl_send(
                                            c,
                                            manager,
                                            crowbar_agent_manager_v1::Event::ThreadAllowances {
                                                serial,
                                                allowed: u32::from(allowed),
                                            },
                                        );
                                    }
                                }
                                if g.agent_manager != 0
                                    && let Some(threads) = g.thread_asks.take()
                                {
                                    fake_wl_send(
                                        c,
                                        g.agent_manager,
                                        crowbar_agent_manager_v1::Event::ThreadAsks { threads },
                                    );
                                }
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
                                        // "Notes" (0x3) uses bus PID 4242; other windows belong to PID 5151.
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
                                                    version,
                                                },
                                            );
                                            fake_wl_send(
                                                &mut conn,
                                                registry_id,
                                                wl_registry::Event::Global {
                                                    name: 2,
                                                    interface: crowbar_agent_context_v1::NAME.into(),
                                                    version: crowbar_agent_context_v1::VERSION,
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
                                        assert_eq!(id.version, version);
                                        if id.version >= 2 {
                                            st_wl.lock().unwrap().agent_manager = id.id;
                                        }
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
                                        crowbar_agent_manager_v1::Request::CloseUnseenWindows {
                                            thread_id,
                                            windows,
                                        } => {
                                            st_wl.lock().unwrap().asked_to_close.push((thread_id, windows));
                                        }
                                        crowbar_agent_manager_v1::Request::CloseWindows { thread_id, windows } => {
                                            let mut g = st_wl.lock().unwrap();
                                            g.asked_before_the_end.push((thread_id, windows));
                                        }
                                        crowbar_agent_manager_v1::Request::RevokeThreadShares { thread_id } => {
                                            let mut g = st_wl.lock().unwrap();
                                            g.grants.remove(&thread_id);
                                            g.visual_grants.retain(|(t, _, _), _| t != &thread_id);
                                            g.use_grants.retain(|(t, _), _| t != &thread_id);
                                            g.revoked_threads.push(thread_id);
                                        }
                                        crowbar_agent_manager_v1::Request::CheckThreadAllowances {
                                            serial,
                                            caller,
                                            target,
                                            pending_alias,
                                        } => {
                                            let mut g = st_wl.lock().unwrap();
                                            g.allowance_checks.push((caller.clone(), target.clone()));
                                            let allowed = (!g.root_grants.contains(&target)
                                                || g.root_grants.contains(&caller))
                                                && std::iter::once(&target).chain(pending_alias.as_ref()).all(|id| {
                                                    (!g.grants.contains_key(id)
                                                        || g.grants.get(&caller).is_some_and(|v| v == "allowance"))
                                                        && g.visual_grants.keys().all(|(owner, kind, item)| {
                                                            owner != id
                                                                || g.visual_grants
                                                                    .get(&(caller.clone(), kind.clone(), item.clone()))
                                                                    .is_some_and(|v| v == "allowance")
                                                        })
                                                        && g.use_grants.keys().all(|(owner, item)| {
                                                            owner != id
                                                                || g.use_grants
                                                                    .get(&(caller.clone(), item.clone()))
                                                                    .is_some_and(|v| v == "allowance")
                                                        })
                                                });
                                            if g.hold_allowances {
                                                g.held_allowances.push((serial, allowed));
                                            } else if !g.stall_allowances {
                                                fake_wl_send(
                                                    &mut conn,
                                                    manager_id,
                                                    crowbar_agent_manager_v1::Event::ThreadAllowances {
                                                        serial,
                                                        allowed: u32::from(allowed),
                                                    },
                                                );
                                            }
                                        }
                                        crowbar_agent_manager_v1::Request::Destroy => {}
                                    }
                                }
                            } else if obj == context_id {
                                if let Ok(crowbar_agent_context_v1::Request::Refresh) =
                                    crowbar_agent_context_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    while st_wl.lock().unwrap().hold_refreshes && !stop_wl.load(Ordering::Relaxed) {
                                        std::thread::sleep(Duration::from_millis(2));
                                    }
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
                                    // Sentinel u32::MAX marks a full-tree Replace reset.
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
                                                Some(Ok(tree)) if !removes.contains(&u32::MAX) => tree.nodes.clone(),
                                                _ => Vec::new(),
                                            };
                                            nodes.retain(|n| {
                                                !removes.contains(&n.id) && !staged.iter().any(|s| s.id == n.id)
                                            });
                                            nodes.extend(staged);
                                            let count = nodes.len() as u32;
                                            g.trees.insert(
                                                window,
                                                Ok(FakeTree {
                                                    revision: String::new(),
                                                    nodes,
                                                    focus,
                                                    commands: String::new(),
                                                }),
                                            );
                                            count
                                        };
                                        fake_wl_send(&mut conn, obj, update::Event::Applied { nodes });
                                    }
                                    Ok(update::Request::Offer { .. }) => {}
                                    Ok(update::Request::Destroy) => {
                                        st_wl.lock().unwrap().tree_staged.remove(&obj);
                                    }
                                    Err(_) => {}
                                }
                            } else if let Some(listener) = active_listeners.remove(&obj) {
                                st_wl.lock().unwrap().destroyed_thread_sockets.push((conn_seq, obj));
                                close_listener(listener);
                            }
                        }
                        kept_listeners.extend(active_listeners.drain().map(|(_, listener)| listener));
                        if !st_wl.lock().unwrap().thread_sockets_outlive_connection {
                            kept_listeners.drain(..).for_each(close_listener);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            kept_listeners.into_iter().for_each(close_listener);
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

pub(super) fn mcp_credentials(handle: &FakeHarnessHandle, tid: &str) -> (String, String) {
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

fn a_share_cannot_become_a_wait_note(svc: &mut Service, log: &mut Log, auth: &str, session: &str, shared: &str) {
    let call = json!({
        "op":"mcp-call", "auth":auth, "session":session, "tool":"set_wait",
        "arguments":{"on":"time","in_minutes":30,"note":format!("Review {shared}")}
    });
    let out = svc.handle_request(600, false, true, &call, log);
    let reply = out.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("note"));
    assert!(!reply.to_string().contains(shared));
    assert!(out.broadcasts.is_empty());
}

#[test]
fn wait_approval_and_creation_keep_excerpts_from_the_first_and_later_messages_private() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let clipboard = |thread: &str, text: &str| {
        fulcrum.set_clipboard(json!({"reply":"clipboard","empty":false,"mime":"text/plain",
            "text":text,"bytes":text.len(),"truncated":false}));
        fulcrum.grant(thread, "once");
    };
    clipboard("pending:first", "Client contact: Jane Smith 555 123 4567 today");
    let send = json!({"op":"send","text":"Read this",
        "shares":[{"kind":"clipboard","scope":"once","share_thread":"pending:first"}]});
    let sent = svc.handle_request(1, false, false, &send, &mut log).reply.unwrap();
    let tid = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, tid, "main", "ask-first");
    let (auth, session) = mcp_credentials(&handle, tid);
    clipboard(tid, "Dates: Project Atlas closes Friday at noon");
    let steer = json!({"op":"send","thread":tid,"text":"And this","shares":[{"kind":"clipboard","scope":"once"}]});
    assert_eq!(
        svc.handle_request(1, false, false, &steer, &mut log).reply.unwrap()["state"],
        "steering"
    );
    let steer = handle
        .take_calls()
        .into_iter()
        .find_map(|c| match c {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .unwrap();
    handle.push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
    svc.on_harness_readable(&mut log);
    let excerpts = ["Jane Smith 555 123 4567", "Project Atlas closes Friday"];
    for (index, excerpt) in excerpts.into_iter().enumerate() {
        let input = json!({"on":"time","in_minutes":30,"note":format!("Call {excerpt} tomorrow.")});
        handle.push_event(HarnessEvent::PermissionRequested {
            thread_id: tid.into(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: index as u64 + 1,
            harness_call_id: format!("request-{index}"),
            kind: Some("other".into()),
            title: "crowbar_set_wait".into(),
            detail: Some(input.to_string()),
            path: None,
            answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())],
            questions: Vec::new(),
        });
        for event in svc.on_harness_readable(&mut log).broadcasts {
            assert_ne!(event.message["event"], "request");
            assert!(!event.message.to_string().contains(excerpt));
        }
        a_share_cannot_become_a_wait_note(&mut svc, &mut log, &auth, &session, excerpt);
    }
    assert_eq!(permission_answers(&handle), [(1, None), (2, None)]);
    let note = "Ask Jane about the report.";
    let call = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"set_wait",
        "arguments":{"on":"time","in_minutes":30,"note":note}});
    assert_eq!(
        svc.handle_request(2, false, true, &call, &mut log).reply.unwrap()["ok"],
        true
    );
    let waits = svc
        .handle_request(1, false, false, &json!({"op":"waits"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(waits["waits"].as_array().unwrap().len(), 1);
    assert_eq!(waits["waits"][0]["note"], note);
    drop(svc);
    for path in [db, dir.0.join("lever.log")] {
        let bytes = std::fs::read(path).unwrap();
        for excerpt in excerpts {
            assert!(!bytes.windows(excerpt.len()).any(|bytes| bytes == excerpt.as_bytes()));
        }
    }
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
    drive_harness_start(&mut svc, &mut log, &tid);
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

    fulcrum.grant(&tid, "allowance");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);
    for shared in ["SECRET_CLIPBOARD_TOKEN_9f8e7d6c", "SECRET_SELECTION_TOKEN_1a2b3c4d"] {
        a_share_cannot_become_a_wait_note(&mut svc, &mut log, &auth, &session_tok, shared);
    }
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

    let arch = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "archive", "thread": tid, "archived": true }),
        &mut log,
    );
    assert_eq!(arch.reply.unwrap()["reply"], "archived");
    assert!(fulcrum.revoked_threads().contains(&tid));

    // Drop Service so SQLite checkpoints WAL before inspecting raw bytes on disk.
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
fn resume_reaches_a_waiting_share_even_when_the_store_has_only_finished_turns() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut service, handle, mut log, database) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let sent = service.handle_request(
        1,
        false,
        false,
        &json!({"op":"send","text":"check clipboard"}),
        &mut log,
    );
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut service, &handle, &mut log, &thread, "session", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &thread);
    let paused = service.handle_request(
        50,
        true,
        true,
        &json!({"op":"mcp-call","auth":auth,"session":session,"tool":"read_clipboard","arguments":{}}),
        &mut log,
    );
    assert!(paused.reply.is_none());
    let db = rusqlite::Connection::open(database).unwrap();
    db.execute("UPDATE turns SET state='done',ended_at=2 WHERE thread_id=?1", [&thread])
        .unwrap();
    db.execute(
        "WITH RECURSIVE numbers(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM numbers WHERE n < 100)
         INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT ?1,n,'Question','Answer','done',1,2 FROM numbers",
        [&thread],
    )
    .unwrap();
    let resumed = service.handle_request(2, false, false, &json!({"op":"resume","thread":thread}), &mut log);
    let record = resumed.reply.unwrap();
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 100);
    assert_eq!(turns[0]["share_requests"][0]["state"], "waiting");
    assert_eq!(turns[0]["share_requests"][0]["kind"], "clipboard");
    let list = service.handle_request(3, true, false, &json!({"op":"decisions","version":1}), &mut log);
    assert!(list.broadcasts.is_empty());
    let list = list.reply.unwrap();
    let request = &turns[0]["share_requests"][0]["request"];
    assert_eq!(
        list["decisions"],
        json!([{
            "reason":"clipboard", "origin":"thread", "link":{"thread":thread,"turn":1,"target":{"kind":"share","id":request}}
        }])
    );
    for share in [false, true] {
        let open = json!({"op":"open-request","link":{"thread":thread,"turn":1,"request":request,"share":share}});
        let visit = service.handle_request(4, false, false, &open, &mut log);
        assert_eq!(visit.subscribe.is_some(), share);
        assert_eq!(visit.reply.unwrap()["source"].is_object(), share);
    }
}

#[test]
fn mcp_clipboard_and_selection_pause_for_inline_share_card_and_resume_same_turn() {
    for mode in ["ask-first", "full-access"] {
        clipboard_and_selection_pause_and_resume(mode);
    }
}

fn clipboard_and_selection_pause_and_resume(mode: &str) {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let tid = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "check clipboard", "mode": mode }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", mode);
    handle.take_calls();
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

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

    let premature = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": share_req_id, "answer": "once" }),
        &mut log,
    );
    assert_eq!(premature.reply.unwrap()["code"], "not-shared");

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

    assert!(
        !fulcrum.state.lock().unwrap().grants.contains_key(&t2),
        "one-shot grant must be consumed immediately when queuing"
    );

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
    assert_eq!(steer_send.reply.unwrap()["state"], "steering");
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

    let _ = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "t2" }),
        &mut log,
    );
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

    handle.push_event(HarnessEvent::Act {
        thread_id: tid.clone(),
        harness_call_id: "call-unrelated".into(),
        is_new: false,
        kind: None,
        title: None,
        state: Some("done".into()),
        detail: Some("ls -la\nCargo.toml".into()),
    });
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

    svc.shutdown(&mut log).unwrap();
    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes
            .windows(b"EPHEMERAL_QUEUED_SECRET".len())
            .any(|w| w == b"EPHEMERAL_QUEUED_SECRET"),
        "raw queued clipboard payload must never be persisted to SQLite"
    );

    let (mut svc2, handle2, mut log2, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let _ = svc2.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "go ahead" }),
        &mut log2,
    );
    svc2.on_wake(&mut log2);
    handle2.set_session_mode("ses-r-1", "ask-first");
    drive_harness_start(&mut svc2, &mut log2, &tid);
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
fn a_drawer_send_on_an_idle_thread_in_the_reconnect_cycle_waits_for_a_fresh_socket() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let first = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "look" }), &mut log);
    let reply = first.reply.unwrap();
    let tid = reply["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, tid, "s-1", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, tid, 1);
    handle.take_calls();

    drop(fulcrum);
    let _restarted = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    svc.frames_on_fulcrum_wayland_readable();
    let sent = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "thread": tid, "text": "again" }),
        &mut log,
    );
    assert_eq!(sent.reply.unwrap()["reply"], "sent");
    assert!(svc.fulcrum_wayland_fd().is_some());
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    assert!(!svc.harness_poll_fds().iter().any(|fd| fd.key.thread_id() == Some(tid)));
    drive_init_and_session(&mut svc, &handle, &mut log, tid, "s-1", "ask-first");
    assert_eq!(
        handle
            .wayland_displays()
            .iter()
            .filter(|(thread, display)| {
                thread.as_deref() == Some(tid) && display.as_ref().is_some_and(|path| path.exists())
            })
            .count(),
        2
    );
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { text, .. } if text == "again"))
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_drawer_send_before_the_next_reconnect_gets_a_socket_from_the_restarted_fulcrum() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    svc.set_fulcrum_patience_for_test(LIMIT);
    svc.handle_request(1, false, false, &json!({ "op": "status" }), &mut log);
    drop(fulcrum);
    svc.on_wake(&mut log);
    assert!(svc.fulcrum_wayland_fd().is_none());
    let _restarted = FakeFulcrum::start(&dir.0, enriched_snapshot_a());
    let sent = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "look" }), &mut log);
    let reply = sent.reply.unwrap();
    let tid = reply["thread"].as_str().unwrap();
    assert_eq!(handle.spawns(), 0);
    drive_harness_start(&mut svc, &mut log, tid);
    assert!(handle.wayland_displays().iter().any(|(thread, display)| {
        thread.as_deref() == Some(tid) && display.as_ref().is_some_and(|path| path.exists())
    }));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn lever_proactively_reconnects_to_fulcrum_after_boot_startup_race() {
    let dir = TempDir::new();
    let sock = dir.0.join("late-fulcrum.sock");

    let (mut svc, _handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), sock.clone());
    let wait_ms = svc.poll_timeout_ms();
    assert!(
        wait_ms > 0 && wait_ms <= 2_000,
        "disconnected Fulcrum client must schedule a bounded reconnect wake, got {wait_ms}"
    );

    let fulcrum = FakeFulcrum::start_at(sock.clone(), enriched_snapshot_a(), None);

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

fn second_prompt<'a>(
    calls: &'a [RecordedCall],
    thread: &str,
    session: &str,
    resumed: bool,
) -> (&'a str, &'a [PromptImage]) {
    let mut steps = calls.iter().filter(|call| {
        matches!(
            call,
            RecordedCall::Stopped
                | RecordedCall::KilledTree
                | RecordedCall::CancelSession { .. }
                | RecordedCall::Spawn { .. }
                | RecordedCall::EnsureSession { .. }
                | RecordedCall::SendPrompt { .. }
        )
    });
    if resumed {
        assert!(matches!(steps.next(), Some(RecordedCall::Stopped)));
        assert!(matches!(steps.next(), Some(RecordedCall::Spawn { .. })));
        assert!(matches!(steps.next(), Some(RecordedCall::EnsureSession {
            thread_id, turn: 2, existing_session_id: Some(id), ..
        }) if thread_id == thread && id == session));
    }
    let Some(RecordedCall::SendPrompt {
        thread_id,
        turn,
        session_id,
        images,
        text,
        ..
    }) = steps.next()
    else {
        panic!("expected a prompt on the original session");
    };
    assert_eq!((thread_id.as_str(), *turn, session_id.as_str()), (thread, 2, session));
    assert!(steps.next().is_none());
    (text, images)
}

#[test]
fn an_idle_session_resumes_once_before_the_next_prompt_with_or_without_a_display_share() {
    for (capture, background) in [
        (None, false),
        (Some(("display", "Virtual-1")), false),
        (Some(("window", "0x1")), false),
        (Some(("display", "Virtual-1")), true),
    ] {
        let dir = TempDir::new();
        let fulcrum = display_for_wait(&dir);
        fulcrum.set_window_capture("0x1", json!({"width":80, "height":60, "scale":120}));
        let mut caps = full_capabilities();
        caps.supports_prompt_images = true;
        let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, caps, fulcrum.sock.clone());
        let first = svc.handle_request(1, false, false, &json!({"op":"send","text":"Hello"}), &mut log);
        let thread = first.reply.unwrap()["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, "original", "ask-first");
        finish_turn(&mut svc, &handle, &mut log, &thread, 1);
        assert!(svc.lose_idle_connection_for_test(&thread, "original"));
        handle.take_calls();
        let mut request = json!({"op":"send","thread":thread,"text":"Check the result"});
        if let Some((kind, target)) = capture {
            fulcrum.grant_visual(&thread, kind, target, "once");
            request["shares"] = json!([{"kind":kind,"scope":"once","target":target}]);
        }
        let out = svc.handle_request(1, false, false, &request, &mut log);
        let sent = if capture.is_some() {
            assert!(out.reply.is_none());
            assert_eq!(handle.spawns(), 1);
            assert!(
                !handle
                    .calls()
                    .iter()
                    .any(|c| matches!(c, RecordedCall::Stopped | RecordedCall::SendPrompt { .. }))
            );
            handle.set_background_work(background);
            wait_capture(&mut svc, &mut log)
                .replies
                .into_iter()
                .find(|r| r.peer_id == 1)
                .unwrap()
                .message
        } else {
            out.reply.unwrap()
        };
        assert_eq!(sent["reply"], "sent");
        assert_eq!(sent["turn"], 2);
        if background {
            assert_eq!(handle.spawns(), 1);
        } else {
            drive_harness_start(&mut svc, &mut log, &thread);
            assert_eq!(handle.spawns(), 2, "Share: {capture:?}");
            drive_init_and_session(&mut svc, &handle, &mut log, &thread, "original", "ask-first");
        }
        let calls = handle.take_calls();
        let (text, images) = second_prompt(&calls, &thread, "original", !background);
        assert_eq!(text, "Check the result");
        assert_eq!(images.len(), usize::from(capture.is_some()));
        if let Some((kind, _)) = capture {
            assert_eq!(images[0].mime_type, "image/png");
            let dims = if kind == "display" { (1920, 1080) } else { (80, 60) };
            assert_eq!(decode_png_dims(&images[0].data_base64), dims);
        }
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_share_preserves_only_uninterrupted_quiet_time_after_a_subagent_finishes() {
    for (idle, quiet_after_work, resume) in [
        (1, None, false),
        (30, Some(0), false),
        (30, Some(11), true),
        (30, None, true),
    ] {
        let dir = TempDir::new();
        let fulcrum = display_for_wait(&dir);
        let mut caps = full_capabilities();
        caps.supports_prompt_images = true;
        let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, caps, fulcrum.sock.clone());
        let first = svc.handle_request(1, false, false, &json!({"op":"send","text":"Hello"}), &mut log);
        let thread = first.reply.unwrap()["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, "original", "ask-first");
        handle.push_events([task_helper(&thread, "working"), task_helper(&thread, "done")]);
        svc.on_harness_readable(&mut log);
        finish_turn(&mut svc, &handle, &mut log, &thread, 1);
        assert!(!svc.lose_idle_connection_for_test(&thread, "original"));
        svc.advance_quiet_for_test(&thread, Duration::from_secs(idle)).unwrap();
        assert_eq!(svc.lose_idle_connection_for_test(&thread, "original"), idle == 30);
        handle.take_calls();
        fulcrum.grant_visual(&thread, "display", "Virtual-1", "once");
        let request = json!({"op":"send","thread":thread,"text":"Check the result",
            "shares":[{"kind":"display","scope":"once","target":"Virtual-1"}]});
        assert!(svc.handle_request(1, false, false, &request, &mut log).reply.is_none());
        assert!(!svc.lose_idle_connection_for_test(&thread, "original"));
        if let Some(seconds) = quiet_after_work {
            handle.set_background_work(true);
            svc.on_harness_readable(&mut log);
            handle.set_background_work(false);
            svc.on_harness_readable(&mut log);
            svc.advance_quiet_for_test(&thread, Duration::from_secs(seconds))
                .unwrap();
            svc.on_harness_readable(&mut log);
            assert!(!svc.lose_idle_connection_for_test(&thread, "original"));
        }
        let effects = wait_capture(&mut svc, &mut log);
        let sent = &effects.replies.iter().find(|r| r.peer_id == 1).unwrap().message;
        assert_eq!(sent["reply"], "sent");
        assert_eq!(sent["turn"], 2);
        drive_harness_start(&mut svc, &mut log, &thread);
        assert_eq!(
            handle.spawns(),
            if resume { 2 } else { 1 },
            "idle {idle}, quiet after work during capture {quiet_after_work:?}"
        );
        if resume {
            drive_init_and_session(&mut svc, &handle, &mut log, &thread, "original", "ask-first");
        }
        let calls = handle.take_calls();
        let (text, images) = second_prompt(&calls, &thread, "original", resume);
        assert_eq!(text, "Check the result");
        assert_eq!(images.len(), 1);
        assert_eq!(decode_png_dims(&images[0].data_base64), (1920, 1080));
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn visual_shares_send_acp_image_blocks_or_volatile_0600_fallback_and_never_persist_png_bytes() {
    use std::os::unix::fs::PermissionsExt;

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
            "scale": 180,
            "mime": "image/png",
            "bytes": 67,
            "data_base64": display_b64
        }),
    );

    let mut caps_with_img = full_capabilities();
    caps_with_img.supports_prompt_images = true;
    let (mut svc, handle, mut log, db_path) = build_service_with_fulcrum(&dir, caps_with_img, fulcrum.sock.clone());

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
    let path_end = fb_ctx[path_start..].find(" —").map_or(fb_ctx.len(), |i| path_start + i);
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

    let watch = svc.handle_request(3, false, false, &json!({"op":"list","watch":true}), &mut log);
    assert!(watch.subscribe.is_some());
    let waiting = &watch.reply.unwrap()["threads"][0];
    assert_eq!(waiting["waiting"], true);
    let link = &waiting["pending"][0]["link"];
    assert_eq!(link["request"], req_id);
    assert_eq!(link["share"], true);
    assert_eq!(waiting["pending"][0]["title"], "Share request");
    assert_eq!(waiting["decisions"][0]["reason"], "capture");
    for field in ["decisions", "pending"] {
        assert!(!waiting[field].to_string().contains("notes.md"));
        assert!(!waiting[field].to_string().contains("0x1"));
    }

    let answer = json!({"op":"answer-share", "thread":tid, "request":req_id, "answer":"allowance"});
    let started = svc.handle_request(1, false, false, &answer, &mut log);
    assert!(started.reply.is_none());
    let resolving = &drawer_list(&mut svc, &mut log)["threads"][0];
    assert_eq!(resolving["waiting"], false);
    assert!(resolving.get("pending").is_none());
    assert!(resolving.get("decisions").is_none());
    let rejected = wait_capture(&mut svc, &mut log);
    assert_eq!(rejected.replies.len(), 1);
    assert_eq!(rejected.replies[0].peer_id, 1);
    assert_eq!(rejected.replies[0].message["code"], "not-shared");
    let restored = &drawer_list(&mut svc, &mut log)["threads"][0];
    assert_eq!(restored["waiting"], true);
    assert_eq!(&restored["pending"][0]["link"], link);
    assert_eq!(restored["decisions"], waiting["decisions"]);
    for broadcasts in [started.broadcasts, rejected.broadcasts] {
        assert!(
            broadcasts
                .iter()
                .any(|b| b.thread_id == tid && b.message["event"] == "thread-updated")
        );
    }

    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    let (ans_reply, _, mut other_replies) = request_with_capture(&mut svc, 1, false, false, &answer, &mut log);
    assert_eq!(ans_reply.unwrap()["reply"], "ok");
    let answered = &drawer_list(&mut svc, &mut log)["threads"][0];
    assert_eq!(answered["waiting"], false);
    assert!(answered.get("pending").is_none());
    other_replies.extend(svc.on_wake(&mut log).replies);
    assert_eq!(other_replies.iter().filter(|r| r.peer_id == 70).count(), 1);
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
        begins: false,
    });
    handle.push_event(HarnessEvent::SubagentMessage {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-img-1".into(),
        title: None,
        role: "answer".into(),
        text: format!("{} done", &attached_b64[14..]),
        begins: false,
    });
    handle.push_event(HarnessEvent::UnknownUpdate {
        thread_id: tid.clone(),
        raw_json: json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "image", "data": window_b64 } })
            .to_string(),
        plain_text: format!("image note {window_b64}"),
    });
    svc.on_harness_readable(&mut log);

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

    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-h1".into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        launch: None,
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SubagentMessage {
        thread_id: tid.clone(),
        harness_subagent_id: "sub-h1".into(),
        title: None,
        role: "answer".into(),
        text: "subagent ends with iV".into(),
        begins: false,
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
        launch: None,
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
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "queued" && b.message["state"] == "queued")
        .and_then(|b| b.message["queued"].as_str())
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

    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !fulcrum.ended_turns().contains(&tid) {
        assert!(
            std::time::Instant::now() < deadline,
            "ending a turn must call Fulcrum end_turn for {tid}, got {:?}",
            fulcrum.ended_turns()
        );
        std::thread::sleep(Duration::from_millis(2));
    }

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
    for act in acts {
        if let Some(d) = act["detail"].as_str() {
            assert!(!d.contains(png_base64), "raw PNG base64 leaked into act detail: {d}");
        }
    }

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn input_in_a_window_only_the_person_may_use_says_so_and_raises_no_share_card() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let send = json!({ "op": "send", "text": "approve it in the app" });
    let sent = svc.handle_request(1, false, false, &send, &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "ses-person-only", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &thread);
    let mut call = |peer: u64, tool: &str, arguments: serde_json::Value| {
        let request = json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session,
            "tool": tool,
            "arguments": arguments
        });
        let outcome = svc.handle_request(peer, false, true, &request, &mut log);
        let card = outcome.broadcasts.iter().any(|b| b.message["event"] == "share-request");
        (outcome.reply, card)
    };
    for (peer, tool, arguments) in [
        (90, "key", json!({ "id": "0x1", "key": "Return" })),
        (91, "type", json!({ "id": "0x1", "text": "yes" })),
        (92, "scroll", json!({ "id": "0x1", "x": 10, "y": 10, "dy": 1 })),
        (
            94,
            "act_on_tree",
            json!({ "id": "0x1", "revision": "0123456789abcdef0123456789abcdef", "command": "notes::Save" }),
        ),
        (
            95,
            "act_on_tree",
            json!({ "id": "0x1", "revision": "0123456789abcdef0123456789abcdef", "node": 2, "action": "click" }),
        ),
    ] {
        fulcrum.force_next_input_error("person_only", "only the person can use this app's windows");
        let (reply, card) = call(peer, tool, arguments);
        let reply = reply.unwrap_or_else(|| panic!("{tool} waits for an answer to a share card"));
        assert!(!card, "{tool} raised a share card");
        assert_eq!(reply["ok"], false, "{reply}");
        let text = reply["text"].as_str().unwrap();
        assert!(text.starts_with("Only the person can use this app's windows"), "{text}");
        assert!(!text.contains("not shared"), "{text}");
    }
    let (reply, card) = call(93, "key", json!({ "id": "0x1", "key": "Return" }));
    assert!(
        reply.is_none() && card,
        "a window with no share raised no card: {reply:?}"
    );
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
fn an_exited_harness_finishes_buffered_worker_and_prompt_events_before_teardown() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let tid = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"work"}), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-exit", "ask-first");
    let row = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "worker".into(),
        title: Some("Checker".into()),
        state: Some(state.into()),
        error: None,
        launch: (state == "working").then(Default::default),
    };
    handle.push_event(row("working"));
    svc.on_harness_readable(&mut log);
    let _ = handle.take_calls();
    handle.push_event(row("done"));
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    handle.defer_next_read(&tid);
    handle.mark_exited(&tid);
    svc.on_wake(&mut log);
    assert!(!handle.take_calls().contains(&RecordedCall::KilledTree));
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().contains(&RecordedCall::KilledTree));
    let saved = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":tid}), &mut log)
        .reply
        .unwrap();
    assert_eq!(saved["turns"][0]["state"], "done");
    assert_eq!(saved["turns"][0]["subagents"][0]["state"], "done");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn exited_harness_with_open_stdout_kills_tree_even_when_stale_and_drains_queue_to_fresh_harness() {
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

    let _ = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "free-models", "enabled": true }),
        &mut log,
    );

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

    let steer_out = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "send", "thread": tid, "text": "mid-turn steer" }),
        &mut log,
    );
    assert_eq!(steer_out.reply.unwrap()["state"], "steering");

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

    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let _ = svc.on_harness_readable(&mut log);
    assert_eq!(handle.spawns(), 1);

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

    let (reply, card) = call(&mut svc, &mut log, 30, "capture_window", json!({ "id": "0x1" }));
    assert!(!card, "a locked desktop refuses without a card");
    let reply = reply.unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["text"].as_str().unwrap_or("").to_lowercase().contains("locked"),
        "{reply}"
    );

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

    fulcrum.state.lock().unwrap().visual_grants.clear();
    let (reply, cards, _) = request_with_capture(
        &mut svc,
        64,
        false,
        true,
        &json!({"op":"mcp-call","auth":auth,"session":session_tok,"tool":"zoom",
            "arguments":{"id":"0x1","x":150,"y":150,"width":300,"height":150}}),
        &mut log,
    );
    assert!(reply.is_none());
    let card = &cards
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .unwrap()
        .message;
    let answer = json!({"op":"answer-share","thread":tid,"request":card["request"],"answer":"allowance"});
    let started = svc.handle_request(1, false, false, &answer, &mut log);
    assert!(started.reply.is_none());
    assert_eq!(drawer_list(&mut svc, &mut log)["threads"][0]["waiting"], false);
    let rejected = wait_capture(&mut svc, &mut log);
    assert_eq!(rejected.replies[0].message["code"], "not-shared");
    assert!(
        rejected
            .broadcasts
            .iter()
            .any(|b| b.thread_id == tid && b.message["event"] == "thread-updated")
    );
    let waiting = &drawer_list(&mut svc, &mut log)["threads"][0];
    assert_eq!(waiting["pending"][0]["link"]["request"], card["request"]);
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    let (reply, _, others) = request_with_capture(&mut svc, 1, false, false, &answer, &mut log);
    assert_eq!(reply.unwrap()["reply"], "ok");
    assert!(others.iter().any(|r| r.peer_id == 64 && r.message["ok"] == true));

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
    for person in [false, true] {
        let list = svc
            .handle_request(3, person, false, &json!({"op": "list"}), &mut log)
            .reply
            .unwrap();
        let row = list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["thread"] == tid)
            .unwrap();
        assert_eq!(row["waiting"], false, "person={person}");
        assert!(row.get("pending").is_none());
    }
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
    a_share_cannot_become_a_wait_note(&mut svc, &mut log, &auth, &tok, "FOOT_SECRET_VISIBLE_LINE");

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

    let idle_push = svc.handle_request(
        203,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STRAY_PUSH" }),
        &mut log,
    );
    assert_eq!(idle_push.reply.unwrap()["accepted"], false);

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
    assert!(
        !a1.get("truncated")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    );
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

    let premature = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "answer-share", "thread": tid, "request": req_id, "answer": "allowance" }),
        &mut log,
    );
    assert_eq!(premature.reply.unwrap()["code"], "not-shared");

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

    {
        let reqs = fulcrum.state.lock().unwrap().input_requests.clone();
        assert_eq!(reqs.len(), 1, "must serialize foot pipe chords: {reqs:?}");
        assert_eq!(reqs[0]["id"], "0x1");
    }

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

    assert!((0..=40).contains(&svc.poll_timeout_ms()));
    std::thread::sleep(Duration::from_millis(50));
    let timed_out = svc.on_wake(&mut log);
    assert_eq!(timed_out.replies.len(), 1);
    assert_eq!(timed_out.replies[0].peer_id, 500);
    assert_eq!(timed_out.replies[0].message["ok"], false);
    assert_eq!(
        fulcrum.state.lock().unwrap().input_requests.len(),
        1,
        "timed-out read must drain before pressing next queued window's chord"
    );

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

    std::thread::sleep(Duration::from_millis(50));
    let out1 = svc.on_wake(&mut log);
    assert_eq!(out1.replies.len(), 1);
    assert_eq!(out1.replies[0].peer_id, 510);
    assert_eq!(fulcrum.state.lock().unwrap().input_requests.len(), 3);

    std::thread::sleep(Duration::from_millis(50));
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
    let stop_all = svc.handle_request(1, false, false, &json!({ "op": "stop-all" }), &mut log);
    assert_eq!(stop_all.reply.unwrap()["reply"], "ok");
    let stop_all_replies = svc.take_peer_replies();
    assert_eq!(stop_all_replies.len(), 9);
    assert!(stop_all_replies.iter().all(|r| r.message["ok"] == false));
    let _ = svc.handle_request(
        802,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STALE_AFTER_STOP_ALL" }),
        &mut log,
    );

    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid1.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    let _ = svc.on_harness_readable(&mut log);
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
            launch: None,
        },
        HarnessEvent::SubagentUpdated {
            thread_id: tid1.clone(),
            harness_subagent_id: "sub-term-1".into(),
            title: Some("Worker".into()),
            state: Some("done".into()),
            error: None,
            launch: None,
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

    let stop_out = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid1 }), &mut log);
    assert_eq!(stop_out.reply.unwrap()["reply"], "ok");
    let stop_replies = svc.take_peer_replies();
    assert_eq!(stop_replies.len(), 1);
    assert_eq!(stop_replies[0].peer_id, 710);
    assert_eq!(stop_replies[0].message["ok"], false);

    let stop2 = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid2 }), &mut log);
    assert_eq!(stop2.reply.unwrap()["reply"], "ok");
    let stop2_replies = svc.take_peer_replies();
    assert_eq!(stop2_replies.len(), 1);
    assert_eq!(stop2_replies[0].peer_id, 711);
    assert_eq!(stop2_replies[0].message["ok"], false);

    let _ = svc.handle_request(
        803,
        true,
        false,
        &json!({ "op": "terminal-text", "scope": "visible", "text": "STALE_AFTER_STOP_1" }),
        &mut log,
    );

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
    let (waited, _) = until_draw_answers(&mut svc, 901, wait_out);
    assert_eq!(waited.unwrap()["ok"], true);
    let reqs = fulcrum.state.lock().unwrap().input_requests.clone();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["op"], "input_wait");
    assert_eq!(reqs[0]["wait_ms"], 300);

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
    let mut ui_pixels = vec![0u8; (w * h * 4) as usize];
    for px in ui_pixels.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0x12, 0x0d, 0x08, 0xff]);
    }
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
        &json!({ "op": "send", "text": "inspect window", "cwd": project.to_string_lossy() }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-small-cap", "ask-first");
    fulcrum.grant_visual(&tid, "window", "0x1", "allowance");
    fulcrum.grant_visual(&tid, "display", "DP-1", "allowance");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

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
    let saved = steer_opt.expect("the message is saved with its capture");
    assert_eq!(saved["state"], "steering", "{saved}");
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
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "queued" && b.message["state"] == "queued")
        .and_then(|b| b.message["queued"].as_str())
        .expect("queued message id after declined steer")
        .to_string();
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
    let bad_runtime = dir.0.join("not-a-directory");
    std::fs::write(&bad_runtime, b"x").unwrap();
    svc.set_capture_runtime_dir_for_test(bad_runtime);
    let _ = svc.handle_request(1, false, false, &json!({ "op": "hello", "surface": true }), &mut log);

    let send1 = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "text": "hello", "cwd": project.to_string_lossy() }),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = send1["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-vol-fail", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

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
            &json!({ "op": "send", "text": "wait for process", "cwd": project.to_string_lossy() }),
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
    let wake = svc.on_wake(&mut log);
    assert!(
        !wake.replies.iter().any(|r| r.peer_id == wait_peer_id),
        "wait must already be removed after prompt completion"
    );

    svc.shutdown(&mut log).unwrap();
}

#[test]
fn stop_preempts_draw_wait_while_thread_socket_accept_queue_is_full() {
    let dir = TempDir::new();
    let path = dir.0.join("full");
    let _full = common::full_socket::bind(&path);
    let fulcrum = FakeFulcrum::start_at(dir.0.join("fulcrum-wl"), enriched_snapshot_a(), Some(path));
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let sent = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "send", "text": "wait for a draw" }),
        &mut log,
    );
    let tid = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");

    let (auth, session) = mcp_credentials(&handle, &tid);
    let start = std::time::Instant::now();
    let wait = svc.handle_request(
        77,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": session, "tool": "wait",
            "arguments": { "id": "0x1", "wait_ms": 5000 }
        }),
        &mut log,
    );
    assert!(wait.reply.is_none() && wait.broadcasts.is_empty());
    assert!((0..=25).contains(&svc.poll_timeout_ms()));
    let stop = svc.handle_request(1, true, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    let reply = svc.take_peer_replies().into_iter().find(|r| r.peer_id == 77).unwrap();
    assert_eq!(reply.message["ok"], false);
    assert_eq!(reply.message["text"], "This turn was stopped.");
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { session_id } if session_id == "s-1"))
    );
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    let ended = svc.on_harness_readable(&mut log);
    assert!(
        ended
            .broadcasts
            .iter()
            .any(|b| b.message["thread"] == tid && b.message["turn"] == 1 && b.message["event"] == "stopped")
    );
    assert!(
        start.elapsed() < Duration::from_secs(8),
        "Stop must not wait out the draw wait's own 9 s limit: {:?}",
        start.elapsed()
    );
    svc.shutdown(&mut log).unwrap();
}

fn share_card_for_wait(svc: &mut Service, wait: RequestOutcome, log: &mut Log) -> String {
    assert!(wait.reply.is_none(), "{:?}", wait.reply);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut broadcasts = wait.broadcasts;
    loop {
        let card = broadcasts
            .iter()
            .find(|b| b.message["event"] == "share-request" && b.message["state"] == "waiting");
        if let Some(card) = card {
            return card.message["request"].as_str().unwrap().to_string();
        }
        assert!(std::time::Instant::now() < deadline, "the wait asked for no share");
        std::thread::sleep(Duration::from_millis(1));
        broadcasts = svc.on_wake(log).broadcasts;
    }
}

#[test]
fn approved_draw_wait_peer_disconnect_replies_to_surviving_peer_in_both_orders() {
    let dir = TempDir::new();
    let project = dir.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().draw_wait_delay = Duration::from_millis(30);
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
            &json!({ "op": "send", "text": "draw wait", "cwd": project.to_string_lossy() }),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = send_out["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-draw-disc", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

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
    let req_id_1 = share_card_for_wait(&mut svc, wait1, &mut log);

    let answer = json!({"op":"answer-share","thread":tid,"request":req_id_1,"answer":"once"});
    let rejected = svc.handle_request(shell_peer_1, false, false, &answer, &mut log);
    let (reply, updates) = if let Some(reply) = rejected.reply {
        (reply, rejected.broadcasts)
    } else {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let effects = svc.on_wake(&mut log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == shell_peer_1) {
                break (reply.message, effects.broadcasts);
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    assert_eq!(reply["code"], "not-shared");
    assert!(
        updates
            .iter()
            .any(|b| b.thread_id == tid && b.message["event"] == "thread-updated")
    );
    let waiting = &drawer_list(&mut svc, &mut log)["threads"][0];
    assert_eq!(waiting["pending"][0]["link"]["request"], req_id_1);

    fulcrum.grant_use(&tid, "0x1", "once");
    fulcrum.state.lock().unwrap().stall_granted_wait = true;
    let ans1 = svc.handle_request(shell_peer_1, false, false, &answer, &mut log);
    assert!(ans1.reply.is_none(), "approved stalled draw wait must park");

    svc.on_peer_gone(mcp_peer_1);
    let replies1 = svc.take_peer_replies();
    assert!(
        !replies1.iter().any(|r| r.peer_id == mcp_peer_1),
        "disconnected MCP peer must not receive a reply"
    );
    let shell_reply = replies1
        .iter()
        .find(|r| r.peer_id == shell_peer_1)
        .expect("surviving shell peer must receive a reply");
    assert_eq!(shell_reply.message["reply"], "ok", "{}", shell_reply.message);

    fulcrum.state.lock().unwrap().use_grants.clear();
    fulcrum.state.lock().unwrap().stall_granted_wait = false;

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
    let req_id_2 = share_card_for_wait(&mut svc, wait2, &mut log);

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
            &json!({ "op": "send", "text": "mixed waits", "cwd": project.to_string_lossy() }),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = send_out["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-wait-cap", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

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
    let (reply, broadcasts) = until_draw_answers(&mut svc, paused_draw_peer, paused);
    assert!(reply.is_none());
    let req_id = broadcasts
        .iter()
        .find_map(|b| {
            (b.message["event"] == "share-request").then(|| b.message["request"].as_str().unwrap().to_string())
        })
        .expect("share-request card");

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
    svc.set_fulcrum_patience_for_test(LIMIT);

    fulcrum.grant_use("pending:alias-gen", "0x1", "allowance");
    let (send_reply, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op": "send",
            "text": "wait on alias",
            "cwd": project.to_string_lossy(),
            "shares": [{ "kind": "use_window", "scope": "allowance", "target": "0x1", "share_thread": "pending:alias-gen" }]
        }),
        &mut log,
    );
    let tid = send_reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-alias-gen", "ask-first");
    let (auth, session_tok) = mcp_credentials(&handle, &tid);

    let alias_sockets = |connection: usize| {
        let state = fulcrum.state.lock().unwrap();
        let sockets = state.created_thread_sockets.iter();
        sockets
            .filter(|(seq, _, key)| *seq == connection && key == "pending:alias-gen")
            .count()
    };
    let wait_for_alias_socket = |svc: &mut Service, log: &mut Log, connection: usize, count: usize| {
        let deadline = std::time::Instant::now() + LIMIT;
        while alias_sockets(connection) < count {
            for reply in svc.on_wake(log).replies {
                assert!(![50, 52].contains(&reply.peer_id), "{}", reply.message);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no alias socket on connection #{connection}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    fulcrum.state.lock().unwrap().stall_granted_wait = true;
    let captured = alias_sockets(1);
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
    assert!(
        wait1.reply.is_none(),
        "alias draw wait must park on connection #1: {:?}",
        wait1.reply
    );
    wait_for_alias_socket(&mut svc, &mut log, 1, captured + 1);

    {
        let mut state = fulcrum.state.lock().unwrap();
        state.thread_sockets_outlive_connection = true;
        state.drop_keep_socket_on_next_refresh = true;
    }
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
        "second alias draw wait must park on connection #2: {:?}",
        wait2.reply
    );
    wait_for_alias_socket(&mut svc, &mut log, 2, 1);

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

    svc.on_peer_gone(50);
    // Trigger a manager roundtrip to flush any erroneously queued Destroy on conn #2 before asserting.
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

    let out = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-wait-1", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);

    Store::open(&db_path, unix_now())
        .unwrap()
        .insert_wait(&crowbar_lever::store::WaitRecord {
            id: "w-0123456789ab".into(),
            thread_id: tid.clone(),
            kind: "time".into(),
            spec: r#"{"every":3600,"note":"Check the build log."}"#.into(),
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

    let out = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(out.reply.unwrap()["reply"], "ok");
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");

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

fn set_wait_between_turns(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    project: &std::path::Path,
    arguments: serde_json::Value,
) -> String {
    let sent = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "watch", "cwd": project, "mode": "full-access" }),
        log,
    );
    let tid = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(svc, handle, log, &tid, "watch", "full-access");
    let (auth, session) = mcp_credentials(handle, &tid);
    let call = json!({
        "op": "mcp-call",
        "auth": auth,
        "session": session,
        "tool": "set_wait",
        "arguments": arguments
    });
    let reply = svc.handle_request(2, false, true, &call, log).reply.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    finish_turn(svc, handle, log, &tid, 1);
    svc.on_wake(log);
    assert_ne!(svc.poll_timeout_ms(), 0);
    tid
}

#[test]
fn an_event_read_after_checking_later_waits_keeps_lever_awake_for_one_more_pass() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir(&project).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &project,
        json!({ "on": "file_changed", "path": "result", "repeat": true }),
    );
    std::fs::write(project.join("result"), "ready").unwrap();
    svc.frames_on_wait_fds_ready();
    assert_eq!(svc.poll_timeout_ms(), 0);
    let woke = svc.on_wake(&mut log);
    let messages: Vec<_> = woke
        .broadcasts
        .iter()
        .filter(|b| b.message["event"] == "message" && b.message["origin"] == "wait")
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].message["thread"], tid);
    assert_ne!(svc.poll_timeout_ms(), 0);
    svc.shutdown(&mut log).unwrap();
}

fn notify(svc: &mut Service, log: &mut Log, app: &str) {
    let reply = svc
        .handle_request(1, false, false, &json!({ "op": "notified", "app": app }), log)
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn a_clock_wait_keeps_its_whole_note_through_compaction_and_a_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let note = format!("Read report.\n{}End", "📖".repeat(252));
    assert_eq!(note.len(), 1024);
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"time","in_minutes":600,"every_minutes":30,"note":note}),
    );
    handle.push_event(HarnessEvent::Compaction {
        session_id: "watch".into(),
        id: Some("compact-1".into()),
        status: crowbar_lever::harness::CompactionStatus::Completed,
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|e| e.message["event"] == "compaction" && e.message["state"] == "completed")
    );
    drop(svc);
    let db = rusqlite::Connection::open(db_path).unwrap();
    assert_eq!(
        db.execute("UPDATE waits SET next_at = 1 WHERE thread_id = ?1", [&tid])
            .unwrap(),
        1
    );
    drop(db);

    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let woke = svc.on_wake(&mut log);
    let message = &woke
        .broadcasts
        .iter()
        .find(|e| e.message["event"] == "message")
        .unwrap()
        .message;
    assert_eq!(message["origin"], "wait");
    let prompt = message["text"].as_str().unwrap();
    assert!(prompt.starts_with(&format!("{note}\n\n[A wait you set came: Every 30 minutes.]\n")));
    assert!(prompt.contains(r#""event":"time""#));
    assert!(prompt.contains("local time") && prompt.contains("late"), "{prompt}");
    let timing: serde_json::Value =
        serde_json::from_str(prompt.lines().find(|line| line.starts_with('{')).unwrap()).unwrap();
    assert_eq!(timing["at"], 1);
    assert!(timing["late_by_seconds"].as_i64().unwrap() > 3600);
    assert!(timing["now"].is_string());
    assert!(prompt.contains("waits again"));
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "watch", "full-access");
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt {turn: 2, text, ..} if text == prompt))
    );
    let waits = svc
        .handle_request(1, false, false, &json!({"op":"waits"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(waits["waits"][0]["note"], note);
    assert_eq!(waits["waits"][0]["turns"], 1);
    assert!(
        !std::fs::read_to_string(dir.0.join("lever.log"))
            .unwrap()
            .contains("Read report.")
    );
}

#[test]
fn a_matched_interval_does_not_repeat_its_instant_after_the_clock_moves_back() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let at = unix_now() + 3600;
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"time","at":at,"every_minutes":1440,"note":"Review the build."}),
    );
    drop(svc);
    let db = rusqlite::Connection::open(db_path).unwrap();
    let pending = json!({"matched":true,"event":"time","at":at});
    assert_eq!(
        db.execute(
            "UPDATE waits SET pending = ?1 WHERE thread_id = ?2",
            rusqlite::params![pending.to_string(), tid]
        )
        .unwrap(),
        1
    );
    drop(db);
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let woke = svc.on_wake(&mut log);
    assert_eq!(
        woke.broadcasts.iter().filter(|e| e.message["origin"] == "wait").count(),
        1
    );
    let message = woke.broadcasts.iter().find(|e| e.message["origin"] == "wait").unwrap();
    let text = message.message["text"].as_str().unwrap();
    assert!(
        text.contains("The clock moved back after this reminder came."),
        "{text}"
    );
    let timing: serde_json::Value =
        serde_json::from_str(text.lines().find(|line| line.starts_with('{')).unwrap()).unwrap();
    assert_eq!(timing["late_by_seconds"], 0);
    assert!(timing["delivered_at"].as_i64().unwrap() < at);
    assert_eq!(timing["at"], at);
    let reply = svc
        .handle_request(1, false, false, &json!({"op":"waits","thread":tid}), &mut log)
        .reply
        .unwrap();
    assert_eq!(reply["waits"][0]["turns"], 1);
    assert_eq!(reply["waits"][0]["next"], at + 86_400);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_calendar_wait_missed_for_weeks_starts_one_late_turn_and_keeps_its_weekday_after_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let note = "Read the weekly report.\nPost the totals here.";
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"time","at":"09:00","weekdays":["monday"],"note":note}),
    );
    let waits = json!({"op":"waits","thread":tid});
    let first = svc.handle_request(1, false, false, &waits, &mut log).reply.unwrap();
    let schedule = &first["waits"][0];
    let expected = schedule["next"].as_i64().unwrap();
    assert_eq!(schedule["what"], "9:00 AM on Mon");
    let zone = crowbar_ipc::time_zone::linked_zone(std::path::Path::new(crowbar_ipc::time_zone::LOCALTIME)).unwrap();
    let bytes =
        crowbar_ipc::time_zone::read_zone(std::path::Path::new(crowbar_ipc::time_zone::ZONEINFO_DIR), &zone).unwrap();
    let zone = jiff::tz::TimeZone::tzif(&zone, &bytes).unwrap();
    let local = |at| zone.to_datetime(jiff::Timestamp::from_second(at).unwrap());
    let next = local(expected);
    assert_eq!(next.weekday(), jiff::civil::Weekday::Monday);
    assert_eq!((next.hour(), next.minute()), (9, 0));
    let missed = zone
        .to_timestamp(next.checked_sub(jiff::Span::new().weeks(3)).unwrap())
        .unwrap()
        .as_second();
    drop(svc);
    let db = rusqlite::Connection::open(&db_path).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE waits SET next_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![missed, tid]
        )
        .unwrap(),
        1
    );
    drop(db);

    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let before = unix_now();
    let woke = svc.on_wake(&mut log);
    let after = unix_now();
    let messages = woke
        .broadcasts
        .iter()
        .filter(|e| e.message["origin"] == "wait")
        .collect::<Vec<_>>();
    assert_eq!(messages.len(), 1);
    let prompt = messages[0].message["text"].as_str().unwrap();
    let details = prompt
        .strip_prefix(&format!("{note}\n\n[A wait you set came: 9:00 AM on Mon.]\n"))
        .unwrap();
    let timing: serde_json::Value = serde_json::from_str(details.lines().next().unwrap()).unwrap();
    assert_eq!(timing["event"], "time");
    assert_eq!(timing["at"], missed);
    let late = timing["late_by_seconds"].as_i64().unwrap();
    assert!((before..=after).contains(&(missed + late)));
    let now = local(missed + late);
    let time = crowbar_protocol::time_format::TimeFormat::TwelveHour.clock(
        now.hour() as u32,
        now.minute() as u32,
        Some(now.second() as u32),
    );
    let stamp = format!("{time} on {}", now.date());
    assert_eq!(timing["now"], stamp);
    assert!(prompt.contains(&format!("The local time is {stamp}.")));
    assert!(prompt.contains(&format!("{} days", late / 86400)) && prompt.contains("late."));
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "watch", "full-access");
    assert_eq!(
        handle
            .take_calls()
            .iter()
            .filter(|c| matches!(c, RecordedCall::SendPrompt {turn:2,text,..} if text==prompt))
            .count(),
        1
    );
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);
    drop(svc);

    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let woke = svc.on_wake(&mut log);
    assert!(!woke.broadcasts.iter().any(|event| event.message["origin"] == "wait"));
    let reply = svc.handle_request(1, false, false, &waits, &mut log).reply.unwrap();
    let resumed = &reply["waits"][0];
    assert_eq!(resumed["turns"], 1);
    assert_eq!(resumed["note"], note);
    assert_eq!(resumed["calendar"], schedule["calendar"]);
    assert_eq!(resumed["next"], expected);
    assert_ne!(resumed["came"], true);
    assert_ne!(svc.poll_timeout_ms(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_clock_wait_with_a_damaged_note_cannot_start_a_turn_while_lever_runs() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"time","in_minutes":600,"note":"Review the report."}),
    );
    let db = rusqlite::Connection::open(db_path).unwrap();
    assert_eq!(
        db.execute("UPDATE waits SET next_at = 1, spec = '{}' WHERE thread_id = ?1", [&tid])
            .unwrap(),
        1
    );
    for _ in 0..2 {
        let woke = svc.on_wake(&mut log);
        assert!(!woke.broadcasts.iter().any(|e| e.message["event"] == "message"));
        assert_ne!(svc.poll_timeout_ms(), 0);
    }
}

#[test]
fn a_saved_clock_wait_with_an_unreadable_note_cannot_start_a_turn_after_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"time","in_minutes":600,"note":"Review the report."}),
    );
    drop(svc);
    let db = rusqlite::Connection::open(db_path).unwrap();
    for (id, spec, pending) in [
        ("w-blank", json!({"every":null,"note":" "}), None),
        ("w-missing", json!({"every":null}), None),
        (
            "w-pending",
            json!({"every":null,"note":[]}),
            Some(r#"{"event":"time"}"#),
        ),
    ] {
        db.execute(
            "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,pending,created_at)
             VALUES (?1,?2,'time',?3,'At a time',0,1,?4,1)",
            (id, &tid, spec.to_string(), pending),
        )
        .unwrap();
    }
    drop(db);

    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let woke = svc.on_wake(&mut log);
    assert!(!woke.broadcasts.iter().any(|e| e.message["event"] == "message"));
    assert_eq!(handle.spawns(), 0);
    assert_ne!(svc.poll_timeout_ms(), 0);
}

#[test]
fn a_failed_wait_turn_commit_keeps_the_event_for_exactly_one_turn_after_restart() {
    for repeat in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
        let tid = set_wait_between_turns(
            &mut svc,
            &handle,
            &mut log,
            &dir.0,
            json!({"on":"notification_arrived","repeat":repeat,"note":"Review the incoming report."}),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        refuse_turn_commit(&db);
        db.execute_batch(
            "CREATE TRIGGER no_reinsert BEFORE INSERT ON waits
             BEGIN SELECT RAISE(ABORT, 'still full'); END;
             CREATE TRIGGER no_rewind BEFORE UPDATE OF turns ON waits WHEN NEW.turns < OLD.turns
             BEGIN SELECT RAISE(ABORT, 'still full'); END;",
        )
        .unwrap();
        handle.take_calls();
        notify(&mut svc, &mut log, "Editor");
        let woke = svc.on_wake(&mut log);
        assert!(!woke.broadcasts.iter().any(|b| b.message["event"] == "message"));
        assert!(
            !handle
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
        );
        assert!(svc.poll_timeout_ms() > 0);
        drop(svc);
        let pending: i64 = db
            .query_row(
                "SELECT count(*) FROM waits WHERE pending LIKE '%Editor%' AND turns = 0 AND fired = '[]'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pending, 1, "repeat={repeat}");
        db.execute_batch("DROP TRIGGER refuse_turn; DROP TRIGGER no_reinsert; DROP TRIGGER no_rewind;")
            .unwrap();

        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let woke = svc.on_wake(&mut log);
        let message = woke
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "message")
            .unwrap();
        assert_eq!(message.message["origin"], "wait");
        assert!(message.message["wait"].is_string());
        assert!(
            message.message["text"]
                .as_str()
                .unwrap()
                .starts_with("Review the incoming report.\n\n[A wait you set came: ")
        );
        assert_eq!(message.message["turn"], 2);
        drive_init_and_session(&mut svc, &handle, &mut log, &tid, "watch", "full-access");
        let calls = handle.take_calls();
        let mut prompts = calls.iter().filter(|c| matches!(c, RecordedCall::SendPrompt { .. }));
        assert!(
            matches!(prompts.next(), Some(RecordedCall::SendPrompt { turn: 2, text, .. }) if text.contains("Editor") && text == &message.message["text"])
        );
        assert!(prompts.next().is_none());
        drop(svc);

        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let woke = svc.on_wake(&mut log);
        assert!(!woke.broadcasts.iter().any(|b| b.message["event"] == "message"));
        assert_eq!(handle.spawns(), 0);
        let record = svc
            .handle_request(1, false, false, &json!({"op":"resume","thread":tid}), &mut log)
            .reply
            .unwrap();
        assert_eq!(record["turns"].as_array().unwrap().len(), 2);
        assert_eq!(record["turns"][1]["origin"], "wait");
        assert_eq!(record["turns"][1]["state"], "interrupted");
        assert_eq!(record["turns"][1]["message"], message.message["text"]);
        let waits = svc
            .handle_request(1, false, false, &json!({"op":"waits"}), &mut log)
            .reply
            .unwrap();
        assert_eq!(waits["waits"].as_array().unwrap().len(), usize::from(repeat));
        if repeat {
            assert_eq!(waits["waits"][0]["turns"], 1);
            assert_eq!(waits["waits"][0]["note"], "Review the incoming report.");
        }
    }
}

#[test]
fn a_stop_before_the_wait_turn_retry_outlasts_a_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"notification_arrived","repeat":true}),
    );
    let db = rusqlite::Connection::open(db_path).unwrap();
    refuse_turn_commit(&db);
    notify(&mut svc, &mut log, "Editor");
    let woke = svc.on_wake(&mut log);
    assert!(!woke.broadcasts.iter().any(|b| b.message["event"] == "message"));
    let stop = svc.handle_request(1, false, false, &json!({"op":"stop","thread":tid}), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    drop(svc);
    db.execute_batch("DROP TRIGGER refuse_turn").unwrap();

    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    svc.on_wake(&mut log);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    assert_eq!(handle.spawns(), 0);
    let sent = svc.handle_request(
        1,
        false,
        false,
        &json!({"op":"send","thread":tid,"text":"continue"}),
        &mut log,
    );
    assert_eq!(sent.reply.unwrap()["turn"], 2);
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "watch", "full-access");
    finish_turn(&mut svc, &handle, &mut log, &tid, 2);
    svc.on_wake(&mut log);
    let calls = handle.take_calls();
    let texts: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            RecordedCall::SendPrompt { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["continue"]);
}

#[test]
fn a_wait_follows_queued_input_and_carries_its_origin_on_insert() {
    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc, handle, mut log, db_path) = build_service(&dir, caps, None);
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"notification_arrived"}),
    );
    let db = rusqlite::Connection::open(db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE observed (turn INTEGER, origin TEXT);
         CREATE TRIGGER remember_origin AFTER INSERT ON turns
         BEGIN INSERT INTO observed VALUES (NEW.turn_number, NEW.origin); END;",
    )
    .unwrap();
    handle.take_calls();
    for (text, reply) in [("work", "sent"), ("next", "queued")] {
        let out = svc.handle_request(
            1,
            false,
            false,
            &json!({"op":"send","thread":tid,"text":text}),
            &mut log,
        );
        assert_eq!(out.reply.unwrap()["reply"], reply);
    }
    notify(&mut svc, &mut log, "Editor");
    svc.on_wake(&mut log);
    for turn in [2, 3] {
        finish_turn(&mut svc, &handle, &mut log, &tid, turn);
        svc.on_wake(&mut log);
    }
    let prompts: Vec<_> = handle
        .take_calls()
        .into_iter()
        .filter_map(|c| match c {
            RecordedCall::SendPrompt { turn, text, .. } => Some((turn, text)),
            _ => None,
        })
        .collect();
    assert_eq!(prompts.len(), 3);
    assert_eq!(prompts[1], (3, "next".into()));
    assert_eq!(prompts[2].0, 4);
    assert!(prompts[2].1.contains("Editor"));
    let origins = db
        .prepare("SELECT origin FROM observed ORDER BY turn")
        .unwrap()
        .query_map([], |r| r.get::<_, Option<String>>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(origins, [None, None, Some("wait".into())]);
}

#[test]
fn a_nonmatching_or_held_notification_allows_sleep_after_one_pass() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let tid = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({ "on": "notification_arrived", "app": "Editor" }),
    );
    let dropped = |svc: &mut Service, log: &mut Log, app: &str| {
        notify(svc, log, app);
        assert_eq!(svc.poll_timeout_ms(), 0);
        let woke = svc.on_wake(log);
        assert!(!woke.broadcasts.iter().any(|b| b.message["event"] == "message"));
        assert_ne!(svc.poll_timeout_ms(), 0);
    };
    dropped(&mut svc, &mut log, "Mail");
    let stop = svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    dropped(&mut svc, &mut log, "Editor");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn lever_can_sleep_with_a_second_notification_while_it_retries_saving_the_first() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({ "on": "notification_arrived" }),
    );
    let db = rusqlite::Connection::open(db_path).unwrap();
    db.execute_batch("CREATE TRIGGER deny_wait BEFORE UPDATE ON waits BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
        .unwrap();
    notify(&mut svc, &mut log, "Editor");
    let woke = svc.on_wake(&mut log);
    assert!(!woke.broadcasts.iter().any(|b| b.message["event"] == "message"));
    notify(&mut svc, &mut log, "Mail");
    assert!((1..=5000).contains(&svc.poll_timeout_ms()));
    db.execute_batch("DROP TRIGGER deny_wait").unwrap();
    let woke = svc.on_wake(&mut log);
    let message = woke.broadcasts.iter().find(|b| b.message["origin"] == "wait").unwrap();
    assert!(message.message["text"].as_str().unwrap().contains("Editor"));
    assert_ne!(svc.poll_timeout_ms(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_wait_left_on_an_archived_thread_is_held_and_starts_nothing() {
    let dir = TempDir::new();
    let db_path = dir.0.join("lever.db");
    {
        let store = Store::open(&db_path, unix_now()).unwrap();
        let now = unix_now();
        store
            .begin_turn(
                "t-0123456789ab",
                Some(crowbar_lever::store::NewThread {
                    project: None,
                    title: "Archived",
                    cwd: "/tmp",
                    harness_instance: "fake",
                    harness_name: "Fake",
                    mode: "ask-first",
                }),
                "hello",
                None,
                now - 100,
            )
            .unwrap();
        store
            .finish_turn("t-0123456789ab", 1, &TurnState::Done, None, now - 90)
            .unwrap();
        store
            .insert_wait(&crowbar_lever::store::WaitRecord {
                id: "w-0123456789ab".into(),
                thread_id: "t-0123456789ab".into(),
                kind: "time".into(),
                spec: r#"{"every":null,"note":"Check the archived report."}"#.into(),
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
            .any(|b| b.message["event"] == "wait" && b.message["state"] == "held"),
        "the wait is held"
    );
    assert_eq!(handle.spawns(), 0, "no harness starts for an archived thread");
    let out = svc.handle_request(1, false, false, &json!({ "op": "waits" }), &mut log);
    assert_eq!(out.reply.unwrap()["waits"][0]["held"], "stop");
    svc.on_wake(&mut log);
    assert_ne!(svc.poll_timeout_ms(), 0, "Lever spins on an archived thread's wait");
}

fn display_for_wait(dir: &TempDir) -> FakeShareFulcrum {
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_display_capture(
        "Virtual-1",
        json!({
            "reply": "capture", "kind": "display", "name": "Virtual-1", "width": 1920, "height": 1080,
            "scale": 120, "mime": "image/png", "bytes": 67,
            "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
        }),
    );
    fulcrum
}

fn stop_with_hourly_wait(svc: &mut Service, log: &mut Log, db_path: &std::path::Path, tid: &str) {
    Store::open(db_path, unix_now())
        .unwrap()
        .insert_wait(&crowbar_lever::store::WaitRecord {
            id: "w-0123456789ac".into(),
            thread_id: tid.to_string(),
            kind: "time".into(),
            spec: r#"{"every":3600,"note":"Check the build log."}"#.into(),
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
    svc.handle_request(1, false, false, &json!({ "op": "stop", "thread": tid }), log);
    assert_eq!(first_wait_held(svc, log), "stop");
}

fn thread_process(
    svc: &mut Service,
    log: &mut Log,
    dir: &TempDir,
    thread: &str,
) -> crowbar_lever::channel::PeerProcess {
    let pid = std::process::id();
    let root = dir
        .0
        .join(format!("simulated-groups-{}", crowbar_lever::sys::random_hex(8)));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("cgroup.procs"), "").unwrap();
    svc.set_cgroup_root_for_test(root, log);
    let group = svc.place_thread_for_test(thread).unwrap();
    std::fs::write(group.join("cgroup.procs"), pid.to_string()).unwrap();
    std::fs::write(group.join("cgroup.kill"), "").unwrap();
    std::fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    crowbar_lever::channel::PeerProcess {
        pid,
        start_time: crowbar_lever::sys::start_time(pid),
    }
}

#[test]
fn a_cancelled_capture_send_leaves_nothing_a_threads_message_could_lift_a_stop_with() {
    let dir = TempDir::new();
    let fulcrum = display_for_wait(&dir);
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let out = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-wait-2", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    stop_with_hourly_wait(&mut svc, &mut log, &db_path, &tid);

    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let send = json!({
        "op": "send", "thread": tid, "text": "look at the screen",
        "shares": [{ "kind": "display", "scope": "once", "target": "Virtual-1" }]
    });
    assert!(svc.handle_request(1, false, false, &send, &mut log).reply.is_none());
    svc.on_peer_gone(1);
    let _ = wait_capture(&mut svc, &mut log);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");

    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let out = svc.handle_thread_request(2, false, &tid, &send, &mut log);
    assert!(out.reply.is_none(), "the reply waits on the capture");
    let eff = wait_capture(&mut svc, &mut log);
    let sent = eff.replies.iter().find(|r| r.peer_id == 2).expect("the send's reply");
    assert!(sent.subscribe.is_none());
    assert_eq!(sent.message["reply"], "sent", "{}", sent.message);
    assert_eq!(
        first_wait_held(&mut svc, &mut log),
        "stop",
        "a thread lifted the person's Stop"
    );

    svc.shutdown(&mut log).unwrap();
    drop(fulcrum);
}

fn thread_send_after_stop(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, String) {
    let (mut svc, handle, mut log, db_path) = build_service(dir, full_capabilities(), None);
    let out = svc.handle_request(1, true, false, &json!({"op":"send", "text":"first"}), &mut log);
    let tid = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "session", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    stop_with_hourly_wait(&mut svc, &mut log, &db_path, &tid);
    let send = json!({"op":"send", "thread":tid, "text":"from a thread"});
    let out = svc.handle_thread_request(2, true, &tid, &send, &mut log);
    assert!(out.subscribe.is_none());
    let reply = out.reply.unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    (svc, handle, log, tid)
}

#[test]
fn a_threads_message_cannot_release_the_hold_on_harness_requests() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, tid) = thread_send_after_stop(&dir);
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: tid,
        harness_subagent_id: None,
        subagent_title: None,
        handle: 42,
        harness_call_id: "call-perm".into(),
        kind: Some("command".into()),
        title: "Run tests".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "request"));
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::AnswerPermission {
            handle: 42,
            answer: None
        }
    )));
}

#[test]
fn only_an_accepted_message_from_the_person_lifts_a_hold_when_steering() {
    for person in [false, true] {
        for expected in ["steered", "queued", "uncertain"] {
            for stopped in [false, true] {
                let dir = TempDir::new();
                let (mut svc, handle, mut log, tid) = thread_send_after_stop(&dir);
                let send = json!({ "op": "send", "thread": tid, "text": "continue" });
                handle.take_hurried();
                let out = if person {
                    svc.handle_request(3, true, false, &send, &mut log)
                } else {
                    svc.handle_thread_request(3, true, &tid, &send, &mut log)
                };
                assert_eq!(out.reply.unwrap()["state"], "steering");
                assert_eq!(out.subscribe.is_some(), person);
                assert_eq!(
                    handle.take_hurried(),
                    usize::from(person),
                    "only the person's message may move what the turn waits on"
                );
                let steer = handle
                    .take_calls()
                    .into_iter()
                    .find_map(|c| match c {
                        RecordedCall::Steer { steer, .. } => Some(steer),
                        _ => None,
                    })
                    .expect("steer");
                assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
                if stopped {
                    svc.handle_request(1, true, false, &json!({ "op": "stop", "thread": tid }), &mut log);
                }
                handle.push_event(match expected {
                    "steered" => HarnessEvent::SteerAnswered { steer, taken: Ok(()) },
                    "queued" => HarnessEvent::SteerAnswered {
                        steer,
                        taken: Err("busy".into()),
                    },
                    _ => HarnessEvent::SteerUncertain { steer },
                });
                let effects = svc.on_harness_readable(&mut log);
                assert!(effects.replies.is_empty());
                let told = &effects.broadcasts[0].message;
                if expected == "steered" {
                    assert_eq!(told["event"], expected);
                } else {
                    let state = if stopped && expected == "queued" {
                        "dropped"
                    } else {
                        expected
                    };
                    assert_eq!(told["state"], state, "{told}");
                }
                let lifted = person && !stopped && expected != "uncertain";
                assert_eq!(first_wait_held(&mut svc, &mut log).is_null(), lifted);
                assert_eq!(
                    effects
                        .broadcasts
                        .iter()
                        .any(|b| b.message["event"] == "wait" && b.message["state"] == "waiting"),
                    lifted
                );
            }
        }
    }
}

#[test]
fn a_send_that_waits_for_history_and_then_a_capture_keeps_the_original_caller() {
    let dir = TempDir::new();
    let fulcrum = display_for_wait(&dir);
    let (mut svc, handle, mut log, db_path) =
        build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let tid = "t-0123456789ac".to_string();
    let now = unix_now();
    Store::open(&db_path, now)
        .unwrap()
        .create_discovered_thread(
            &tid,
            "Terminal",
            "/tmp",
            "fake",
            "Fake",
            "terminal",
            "ask-first",
            now,
            now,
        )
        .unwrap();
    stop_with_hourly_wait(&mut svc, &mut log, &db_path, &tid);

    fulcrum.grant_visual(&tid, "display", "Virtual-1", "once");
    let send = json!({
        "op": "send", "thread": tid, "text": "look at the screen",
        "shares": [{ "kind": "display", "scope": "once", "target": "Virtual-1" }]
    });
    let out = svc.handle_thread_request(2, false, &tid, &send, &mut log);
    assert!(out.reply.is_none(), "the reply waits on history");
    drive_harness_start(&mut svc, &mut log, &tid);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::LoadSessionHistory { .. }))
    );
    handle.push_event(HarnessEvent::HistoryLoaded {
        thread_id: tid.clone(),
        history: SessionHistory::default(),
        catalog: None,
    });
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    let eff = wait_capture(&mut svc, &mut log);
    let sent = eff.replies.iter().find(|r| r.peer_id == 2).expect("the send's reply");
    assert!(sent.subscribe.is_none());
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
    {
        let store = Store::open(&db_path, unix_now()).unwrap();
        let now = unix_now();
        store
            .begin_turn(
                "t-0123456789ad",
                Some(crowbar_lever::store::NewThread {
                    project: None,
                    title: "Stopped",
                    cwd: "/tmp",
                    harness_instance: "fake",
                    harness_name: "Fake",
                    mode: "full-access",
                }),
                "hello",
                None,
                now - 100,
            )
            .unwrap();
        store
            .finish_turn("t-0123456789ad", 1, &TurnState::Stopped, None, now - 90)
            .unwrap();
        store.set_waits_stopped(Some("t-0123456789ad"), true).unwrap();
        store.close().unwrap();
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    svc.on_wake(&mut log);

    let out = svc.handle_thread_request(
        2,
        true,
        "t-0123456789ad",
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
        "arguments": { "on": "time", "in_minutes": 600, "note": "Check the build log." }
    });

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
fn a_click_on_a_window_the_thread_has_not_captured_lands_where_a_capture_now_would_show() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = tree_snapshot();
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());

    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "click Save" }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-first-click", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);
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
    let reply = click.reply.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    let reqs = fulcrum.input_requests();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(
        (reqs[0]["op"].as_str(), reqs[0]["x"].as_i64(), reqs[0]["y"].as_i64()),
        (Some("input_click"), Some(90), Some(96))
    );

    let outside = svc.handle_request(
        92,
        false,
        true,
        &json!({
            "op": "mcp-call", "auth": auth, "session": tok,
            "tool": "click", "arguments": { "id": "0x3", "x": 800, "y": 100 }
        }),
        &mut log,
    );
    let outside = outside.reply.unwrap();
    assert_eq!(outside["ok"], false, "{outside}");
    assert!(outside["text"].as_str().unwrap().contains("800x600"), "{outside}");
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
    a_share_cannot_become_a_wait_note(&mut svc, &mut log, &auth, &tok, "TREE_SECRET_VALUE");
    assert!(
        text.contains("- button \"Save TREE_SECRET_LABEL\" [focusable] at 180,192 (60,158 240x68) acts: click"),
        "{text}"
    );
    assert!(
        text.contains("- text_input = \"TREE_SECRET_VALUE\" [focusable, editable] at 300,272 (60,238 480x68) acts: click, set_value"),
        "{text}"
    );
    assert!(text.contains("no direct actions"), "{text}");
    assert!(fulcrum.input_requests().is_empty());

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
fn read_tree_gives_the_apps_controls_and_commands_once_without_reading_the_bus_or_acting() {
    use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1::action;
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let app = FakeTree {
        revision: "0123456789abcdef0123456789abcdef".into(),
        nodes: vec![
            FakeTreeNode {
                id: 1,
                parent: 0,
                index: 0,
                role: "window".into(),
                name: "Notes".into(),
                value: String::new(),
                states: 0,
                actions: 0,
                rect: (0, 0, 400, 300),
            },
            FakeTreeNode {
                id: 2,
                parent: 1,
                index: 0,
                role: "text_input".into(),
                name: "Draft".into(),
                value: "app text".into(),
                states: 0,
                actions: action::FOCUS | action::SET_TEXT_SELECTION,
                rect: (0, 0, 400, 150),
            },
        ],
        focus: 2,
        commands: "notes::Save\nnotes::</shared-tree>".into(),
    };
    {
        let mut state = fulcrum.state.lock().unwrap();
        state.snapshot = tree_snapshot();
        state.trees.insert("0x3".into(), Ok(app));
    }
    let (mut svc, handle, mut log, _db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let send = svc.handle_request(
        1,
        false,
        false,
        &json!({ "op": "send", "text": "read Draft" }),
        &mut log,
    );
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-app-tree", "ask-first");
    let (auth, tok) = mcp_credentials(&handle, &tid);
    fulcrum.grant_visual(&tid, "window", "0x3", "allowance");
    let reply = svc
        .handle_request(
            93,
            false,
            true,
            &json!({
                "op": "mcp-call", "auth": auth, "session": tok,
                "tool": "read_tree", "arguments": { "id": "0x3" }
            }),
            &mut log,
        )
        .reply
        .expect("answered");
    assert_eq!(reply["ok"], true, "{reply}");
    let text = reply["text"].as_str().unwrap();
    assert_eq!(text.matches("<shared-tree>").count(), 1, "{text}");
    assert_eq!(text.matches("</shared-tree>").count(), 1, "{text}");
    assert_eq!(text.matches("- window ").count(), 1, "{text}");
    assert_eq!(text.matches("app text").count(), 1, "{text}");
    assert_eq!(text.matches("notes::Save").count(), 1, "{text}");
    assert!(text.contains("node 2 acts: focus"), "{text}");
    assert!(!text.contains("set_text_selection"), "{text}");
    assert!(text.contains("revision 0123456789abcdef0123456789abcdef"), "{text}");
    assert!(fulcrum.input_requests().is_empty());
    assert_eq!(fulcrum.state.lock().unwrap().tree_reads, 1);
    assert!(svc.tree_bridge_fd().is_none());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn act_on_tree_uses_one_input_request_and_never_replays_it_or_records_the_apps_words() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_snapshot(tree_snapshot());
    let (mut svc, handle, mut log, db) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let send = svc.handle_request(1, false, false, &json!({"op":"send","text":"use Notes"}), &mut log);
    let tid = send.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-tree-act", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &tid);
    let revision = "0123456789abcdef0123456789abcdef";
    let command = json!({"id":"0x3", "revision":revision, "command":"notes::TREE_PRIVATE_COMMAND", "wait_ms":100});
    let control = json!({"id":"0x3", "revision":revision, "node":13, "action":"click"});
    let mut call = |arguments: &serde_json::Value, ok: bool, message: &str| {
        let before = fulcrum.input_requests().len();
        let outcome = svc.handle_request(
            93,
            false,
            true,
            &json!({
                "op":"mcp-call","auth":auth,"session":session,"tool":"act_on_tree","arguments":arguments
            }),
            &mut log,
        );
        assert!(!outcome.broadcasts.iter().any(|b| b.message["event"] == "share-request"));
        let reply = outcome.reply.expect("a result without a share card");
        assert_eq!(reply["ok"], ok, "{reply}");
        assert!(reply["text"].as_str().unwrap().contains(message), "{reply}");
        let requests = fulcrum.input_requests();
        assert_eq!(requests.len(), before + 1);
        let request = requests.last().unwrap();
        assert_eq!(request["op"], "act_on_tree");
        assert_eq!(request["thread"], tid);
        assert_eq!(request["revision"], revision);
        assert_eq!(request["id"], "0x3");
        if arguments.get("command").is_some() {
            assert_eq!(request["command"], arguments["command"]);
            assert_eq!(request["node"], 0);
            assert_eq!(request["action"], 0);
            assert_eq!(request["wait_ms"], 100);
        } else {
            assert_eq!(request["command"], "");
            assert_eq!(request["node"], 13);
            assert_eq!(request["action"], 1);
        }
    };
    fulcrum.grant_visual(&tid, "window", "0x3", "allowance");
    call(&command, false, "use share");
    fulcrum.grant_use(&tid, "0x3", "allowance");
    call(&command, true, "accepted the command");
    call(&control, true, "node 13");
    fulcrum.force_next_input_error("invalid_request", "Read the tree again.");
    call(&control, false, "Read the tree again.");
    fulcrum.force_next_input_error("stepped_in", "hold");
    call(&control, false, "stepped in");
    fulcrum.force_next_input_error("stopped", "stop");
    call(&command, false, "stopped");
    fulcrum.force_next_input_error("not_found", "protected");
    call(&control, false, "cannot be targeted");
    fulcrum.force_next_input_error("unavailable", "Check the result before trying again.");
    call(&command, false, "Check the result");
    fulcrum.set_locked(true);
    call(&command, false, "locked");
    fulcrum.set_locked(false);
    fulcrum.state.lock().unwrap().use_grants.clear();
    call(&control, false, "use share");
    fulcrum.set_owner("0x3", &tid);
    call(&command, true, "accepted the command");
    call(&control, true, "node 13");
    fulcrum.force_next_input_error("person_only", "protected");
    call(&command, false, "Only the person");
    let store = Store::open(&db, 1000).unwrap();
    let rec = store.get_thread(&tid).unwrap().unwrap();
    assert!(rec.turns[0].acts.iter().any(|act| act.kind == "input"));
    for act in &rec.turns[0].acts {
        let text = format!("{act:?}");
        assert!(
            !text.contains("TREE_PRIVATE_COMMAND") && !text.contains(revision),
            "{act:?}"
        );
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_tree_act_uses_the_pending_share_or_the_windows_own_thread_once() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_snapshot(tree_snapshot());
    for id in ["0x3", "0x4"] {
        fulcrum.set_window_capture(id, json!({"width": 80,"height": 60,"scale": 120}));
    }
    let alias = "pending:tree-1";
    fulcrum.grant_use(alias, "0x3", "once");
    let mut caps = full_capabilities();
    caps.supports_prompt_images = true;
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, caps, fulcrum.sock.clone());
    let (sent, _, _) = request_with_capture(
        &mut svc,
        1,
        false,
        false,
        &json!({
            "op":"send", "text":"use Notes",
            "shares":[{"kind":"use_window","scope":"once","target":"0x3","share_thread":alias}]
        }),
        &mut log,
    );
    let tid = sent.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "ses-tree-alias", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &tid);
    fulcrum.set_owner("0x4", &tid);
    for (id, expected, locked) in [
        ("0x3", alias, false),
        ("0x3", tid.as_str(), false),
        ("0x4", tid.as_str(), true),
    ] {
        if id == "0x3" && expected == tid {
            fulcrum
                .state
                .lock()
                .unwrap()
                .use_grants
                .remove(&(alias.into(), id.into()));
            fulcrum.grant_use(&tid, id, "once");
        }
        fulcrum.set_locked(locked);
        let before = fulcrum.input_requests().len();
        let (reply, broadcasts, _) = request_with_capture(
            &mut svc,
            2,
            false,
            true,
            &json!({
                "op":"mcp-call","auth":auth,"session":session,"tool":"act_on_tree",
                "arguments":{"id":id,"revision":"0123456789abcdef0123456789abcdef","node":1,"action":"click","capture":locked}
            }),
            &mut log,
        );
        assert!(!broadcasts.iter().any(|b| b.message["event"] == "share-request"));
        let reply = reply.unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        if locked {
            assert_eq!(reply["image"]["mime_type"], "image/png", "{reply}");
        }
        let inputs = fulcrum.input_requests();
        let mut acts = inputs[before..].iter().filter(|request| request["op"] == "act_on_tree");
        assert_eq!(acts.next().unwrap()["thread"], expected);
        assert!(acts.next().is_none());
    }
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

fn diagram_png() -> String {
    use base64::Engine as _;

    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 4, 3);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&[0x88; 4 * 3 * 4]).unwrap();
    }
    base64::engine::general_purpose::STANDARD.encode(&png)
}

fn refuse_turn_commit(db: &rusqlite::Connection) {
    db.execute_batch(
        "CREATE TABLE required (id INTEGER PRIMARY KEY);
         CREATE TABLE missing (id INTEGER REFERENCES required(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER refuse_turn AFTER INSERT ON turns BEGIN INSERT INTO missing VALUES (1); END;",
    )
    .unwrap();
}

#[test]
fn a_refused_turn_commit_starts_nothing_and_removes_only_its_snapshots() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let document = dir.0.join("notes.txt");
    std::fs::write(&document, "Keep the source.").unwrap();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    refuse_turn_commit(&db);
    let status = json!({ "op": "status" });
    let pick = svc.handle_request(1, true, false, &status, &mut log).reply.unwrap()["last_pick"].clone();
    let request = json!({
        "op": "send", "text": "Review this", "mode": "full-access",
        "images": [{ "mime_type": "image/png", "data_base64": diagram_png(), "label": "diagram.png" }],
        "documents": [{ "path": document, "name": "notes.txt" }]
    });
    let out = svc.handle_request(1, true, false, &request, &mut log);
    assert_eq!(out.reply.unwrap()["code"], "storage-error");
    assert!(!out.broadcasts.iter().any(|b| b.message["event"] == "message"));
    assert_eq!(handle.spawns(), 0);
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM threads", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        svc.handle_request(1, true, false, &status, &mut log).reply.unwrap()["last_pick"],
        pick
    );
    assert_eq!(std::fs::read_to_string(&document).unwrap(), "Keep the source.");
    for folder in std::fs::read_dir(dir.0.join("attachments")).unwrap() {
        assert!(std::fs::read_dir(folder.unwrap().path()).unwrap().next().is_none());
    }
    db.execute_batch("DROP TRIGGER refuse_turn").unwrap();
    let sent = svc.handle_request(1, true, false, &request, &mut log).reply.unwrap();
    assert_eq!(sent["reply"], "sent");
    assert_eq!(sent["turn"], 1);
    assert_eq!(handle.spawns(), 1);
    let record = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"resume","thread":sent["thread"]}),
            &mut log,
        )
        .reply
        .unwrap();
    let turn = &record["turns"][0];
    assert_eq!(turn["images"][0]["label"], "diagram.png");
    assert_eq!(turn["documents"][0]["name"], "notes.txt");
}

#[test]
fn a_refused_turn_commit_keeps_the_existing_mode_and_stop() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let sent = svc
        .handle_request(
            1,
            false,
            false,
            &json!({"op":"send","text":"first","mode":"ask-first"}),
            &mut log,
        )
        .reply
        .unwrap();
    let tid = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, tid, "s-mode", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, tid, 1);
    stop_with_hourly_wait(&mut svc, &mut log, &db_path, tid);
    handle.take_calls();

    let db = rusqlite::Connection::open(db_path).unwrap();
    refuse_turn_commit(&db);
    let send = json!({"op":"send","thread":tid,"text":"continue","mode":"full-access"});
    let out = svc.handle_request(1, false, false, &send, &mut log);
    assert_eq!(out.reply.unwrap()["code"], "storage-error");
    assert!(out.broadcasts.is_empty());
    assert!(handle.take_calls().is_empty());
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    let mode = || {
        db.query_row("SELECT mode FROM threads WHERE id = ?1", [tid], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    assert_eq!(mode(), "ask-first");

    db.execute_batch("DROP TRIGGER refuse_turn").unwrap();
    let out = svc.handle_request(1, false, false, &send, &mut log);
    assert_eq!(out.reply.unwrap()["turn"], 2);
    assert_eq!(mode(), "full-access");
    assert_eq!(first_wait_held(&mut svc, &mut log), serde_json::Value::Null);
}

#[test]
fn a_refused_turn_commit_leaves_the_queued_snapshots_for_the_retry() {
    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    caps.supports_prompt_images = true;
    caps.supports_prompt_documents = true;
    let (mut svc, handle, mut log, db_path) = build_service(&dir, caps, None);
    let sent = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"first"}), &mut log)
        .reply
        .unwrap();
    let tid = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, tid, "s-queue", "ask-first");
    handle.take_calls();
    let source = dir.0.join("notes.txt");
    std::fs::write(&source, "Original").unwrap();
    let queued = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op":"send","thread":tid,"text":"read these",
                "images":[{"mime_type":"image/png","data_base64": diagram_png()}],
                "documents":[{"path":source}]
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued");
    std::fs::remove_file(source).unwrap();

    let db = rusqlite::Connection::open(db_path).unwrap();
    refuse_turn_commit(&db);
    finish_turn(&mut svc, &handle, &mut log, tid, 1);
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
    assert_eq!(
        std::fs::read_dir(dir.0.join("attachments").join(tid)).unwrap().count(),
        2
    );
    db.execute_batch("DROP TRIGGER refuse_turn").unwrap();
    svc.on_wake(&mut log);
    let calls = handle.take_calls();
    let prompts = calls
        .iter()
        .filter_map(|c| match c {
            RecordedCall::SendPrompt {
                turn,
                images,
                documents,
                ..
            } => Some((*turn, images, documents)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [(2, images, documents)] = prompts.as_slice() else {
        panic!("expected one prompt for turn 2")
    };
    assert_eq!(images.len(), 1);
    assert_eq!(documents.len(), 1);
    assert_eq!(std::fs::read_to_string(&documents[0].path).unwrap(), "Original");
}

#[test]
fn in_process_image_attachments_persist_read_and_clean_up_on_delete() {
    let encoded = diagram_png();

    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_prompt_images = true;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);

    let out = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "send",
            "text": "",
            "images": [{
                "mime_type": "image/png",
                "data_base64": encoded,
                "label": "diagram.png",
            }]
        }),
        &mut log,
    );
    let reply = out.reply.unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    let thread_id = reply["thread"].as_str().unwrap().to_string();

    let msg_event = out
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "message")
        .expect("message broadcast");
    let broadcast_images = msg_event.message["images"].as_array().expect("images array");
    assert_eq!(broadcast_images.len(), 1);
    let attachment_id = broadcast_images[0]["id"].as_str().unwrap().to_string();
    assert_eq!(broadcast_images[0]["width"], 4);
    assert_eq!(broadcast_images[0]["height"], 3);
    assert_eq!(broadcast_images[0]["label"], "diagram.png");
    assert!(!broadcast_images[0]["thumbnail_base64"].as_str().unwrap().is_empty());

    drive_init_and_session(&mut svc, &handle, &mut log, &thread_id, "s-img", "ask-first");

    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { thread_id: tid, images, .. }
            if tid == &thread_id && images.len() == 1 && images[0].mime_type == "image/png"
    )));

    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread_id.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);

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
    let persisted = resumed["turns"][0]["images"].as_array().expect("persisted images");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0]["id"], attachment_id);
    assert_eq!(persisted[0]["width"], 4);
    assert_eq!(persisted[0]["height"], 3);

    let read = svc
        .handle_request(
            3,
            true,
            false,
            &json!({ "op": "read-attachment", "thread": thread_id, "id": attachment_id }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(read["reply"], "attachment", "{read}");
    assert_eq!(read["mime_type"], "image/png");
    assert_eq!(read["width"], 4);
    assert_eq!(read["height"], 3);
    assert!(!read["data_base64"].as_str().unwrap().is_empty());

    let attachment_dir = dir.0.join("attachments").join(&thread_id);
    assert!(attachment_dir.exists(), "attachment dir exists on disk");

    let _ = svc.handle_request(
        4,
        true,
        false,
        &json!({ "op": "delete", "thread": thread_id }),
        &mut log,
    );
    handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: thread_id.clone(),
        result: Ok(()),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
    assert!(
        !attachment_dir.exists(),
        "attachment dir is cleaned up when thread is deleted"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn in_process_non_vision_image_fallback_and_unqueue_cleans_disk() {
    use base64::Engine as _;

    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 4, 3);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&[0x55; 4 * 3 * 4]).unwrap();
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png);

    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_prompt_images = false;
    caps.supports_steering = false;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);

    let out = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "send",
            "text": "check this",
            "images": [{
                "mime_type": "image/png",
                "data_base64": encoded,
                "label": "chart.png",
            }]
        }),
        &mut log,
    );
    let thread_id = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread_id, "s-novis", "ask-first");

    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { thread_id: tid, images, context, .. }
            if tid == &thread_id
                && images.is_empty()
                && context.as_deref().is_some_and(|ctx| ctx.contains("chart.png") && ctx.contains("attachments/"))
    )));

    let queued = svc
        .handle_request(
            2,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread_id,
                "text": "queued img",
                "images": [{
                    "mime_type": "image/png",
                    "data_base64": encoded,
                    "label": "queued.png",
                }]
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    let queued_id = queued["queued"].as_str().unwrap().to_string();

    let att_dir = dir.0.join("attachments").join(&thread_id);
    assert_eq!(std::fs::read_dir(&att_dir).unwrap().count(), 2);

    let unqueued = svc
        .handle_request(
            3,
            true,
            false,
            &json!({ "op": "unqueue", "thread": thread_id, "queued": queued_id }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(unqueued["reply"], "ok", "{unqueued}");
    assert_eq!(
        std::fs::read_dir(&att_dir).unwrap().count(),
        1,
        "unqueuing removes the unqueued message's attachment file"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn in_process_document_attachments_persist_steer_and_clean_up_on_delete() {
    let dir = TempDir::new();
    let src_dir = dir.0.join("src-docs");
    std::fs::create_dir_all(&src_dir).unwrap();
    let pdf_path = src_dir.join("design.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.7\ndesign spec\n").unwrap();
    let csv_path = src_dir.join("metrics.csv");
    std::fs::write(&csv_path, b"a,b\n1,2\n").unwrap();

    let mut caps = full_capabilities();
    caps.supports_prompt_documents = true;
    caps.supports_steering = true;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);

    let out = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "send",
            "text": "",
            "documents": [{
                "path": pdf_path.to_string_lossy(),
                "name": "design.pdf",
            }]
        }),
        &mut log,
    );
    let reply = out.reply.unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    let thread_id = reply["thread"].as_str().unwrap().to_string();

    let msg_event = out
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "message")
        .expect("message broadcast");
    let broadcast_docs = msg_event.message["documents"].as_array().expect("documents array");
    assert_eq!(broadcast_docs.len(), 1);
    assert_eq!(broadcast_docs[0]["name"], "design.pdf");
    assert_eq!(broadcast_docs[0]["mime_type"], "application/pdf");
    let snap_path = std::path::PathBuf::from(broadcast_docs[0]["path"].as_str().expect("snapshot path"));
    assert!(snap_path.is_file());

    std::fs::remove_file(&pdf_path).unwrap();

    drive_init_and_session(&mut svc, &handle, &mut log, &thread_id, "s-doc", "ask-first");

    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { thread_id: tid, documents, .. }
            if tid == &thread_id
                && documents.len() == 1
                && documents[0].name == "design.pdf"
                && documents[0].mime_type == "application/pdf"
                && documents[0].path == snap_path
    )));

    let steer_out = svc.handle_request(
        2,
        true,
        false,
        &json!({
            "op": "send",
            "thread": thread_id,
            "text": "also check metrics",
            "documents": [{
                "path": csv_path.to_string_lossy(),
            }]
        }),
        &mut log,
    );
    assert_eq!(steer_out.reply.unwrap()["state"], "steering");
    let steer_calls = handle.take_calls();
    let steer_id = steer_calls
        .iter()
        .find_map(|c| match c {
            RecordedCall::Steer {
                thread_id: tid,
                steer,
                documents,
                ..
            } if tid == &thread_id && documents.len() == 1 && documents[0].name == "metrics.csv" => Some(*steer),
            _ => None,
        })
        .expect("steer call with document");

    handle.push_event(HarnessEvent::SteerAnswered {
        steer: steer_id,
        taken: Ok(()),
    });
    let steer_effects = svc.on_harness_readable(&mut log);
    assert!(steer_effects.replies.is_empty());
    assert!(steer_effects.broadcasts.iter().any(|b| {
        b.message["event"] == "steered"
            && b.message["documents"]
                .as_array()
                .is_some_and(|docs| docs.len() == 1 && docs[0]["name"] == "metrics.csv")
    }));

    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread_id.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);

    let resumed = svc
        .handle_request(
            3,
            true,
            false,
            &json!({ "op": "resume", "thread": thread_id }),
            &mut log,
        )
        .reply
        .unwrap();
    let persisted_docs = resumed["turns"][0]["documents"]
        .as_array()
        .expect("persisted documents");
    assert_eq!(persisted_docs.len(), 1);
    assert_eq!(persisted_docs[0]["name"], "design.pdf");
    let persisted_steer_docs = resumed["turns"][0]["steered"][0]["documents"]
        .as_array()
        .expect("persisted steer documents");
    assert_eq!(persisted_steer_docs.len(), 1);
    assert_eq!(persisted_steer_docs[0]["name"], "metrics.csv");

    let attachment_dir = dir.0.join("attachments").join(&thread_id);
    assert!(attachment_dir.exists());

    let _ = svc.handle_request(
        4,
        true,
        false,
        &json!({ "op": "delete", "thread": thread_id }),
        &mut log,
    );
    handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: thread_id.clone(),
        result: Ok(()),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
    assert!(!attachment_dir.exists());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn in_process_document_fallback_and_unqueue_cleans_disk() {
    let dir = TempDir::new();
    let src_dir = dir.0.join("src-docs-fallback");
    std::fs::create_dir_all(&src_dir).unwrap();
    let report = src_dir.join("report.md");
    std::fs::write(&report, b"# Report\n").unwrap();
    let queued_doc = src_dir.join("extra.txt");
    std::fs::write(&queued_doc, b"extra notes").unwrap();

    let mut caps = full_capabilities();
    caps.supports_prompt_documents = false;
    caps.supports_resource_links = false;
    caps.supports_steering = false;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);

    let out = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "send",
            "text": "check this",
            "documents": [{ "path": report.to_string_lossy() }]
        }),
        &mut log,
    );
    let thread_id = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread_id, "s-nodoc", "ask-first");

    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::SendPrompt { thread_id: tid, documents, context, .. }
            if tid == &thread_id
                && documents.is_empty()
                && context.as_deref().is_some_and(|ctx| {
                    ctx.contains("report.md") && ctx.contains("text/markdown") && ctx.contains("attachments/")
                })
    )));

    let queued = svc
        .handle_request(
            2,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread_id,
                "text": "queued doc",
                "documents": [{ "path": queued_doc.to_string_lossy() }]
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    let queued_id = queued["queued"].as_str().unwrap().to_string();

    let att_dir = dir.0.join("attachments").join(&thread_id);
    assert_eq!(std::fs::read_dir(&att_dir).unwrap().count(), 2);

    let unqueued = svc
        .handle_request(
            3,
            true,
            false,
            &json!({ "op": "unqueue", "thread": thread_id, "queued": queued_id }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(unqueued["reply"], "ok", "{unqueued}");
    assert_eq!(std::fs::read_dir(&att_dir).unwrap().count(), 1);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn stuck_queued_message_does_not_spin_poll_timeout_at_zero() {
    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);

    let out = svc.handle_request(1, false, false, &json!({ "op": "send", "text": "first" }), &mut log);
    let tid = out.reply.unwrap()["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-stuck-q", "ask-first");

    let queued = svc
        .handle_request(
            1,
            false,
            false,
            &json!({ "op": "send", "thread": tid, "text": "queued behind" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");

    let _ = svc.handle_request(2, false, false, &json!({ "op": "models" }), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(ModelCatalog {
                efforts: Default::default(),
                switches: Default::default(),
                supported: true,
                models: Vec::new(),
                default_model: None,
                modes: Vec::new(),
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
            }),
        },
    ]);
    svc.on_harness_readable(&mut log);

    finish_turn(&mut svc, &handle, &mut log, &tid, 1);
    svc.on_wake(&mut log);

    assert_ne!(
        svc.poll_timeout_ms(),
        0,
        "a refused queued send must mark drain_stuck and not spin poll_timeout_ms at 0"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn an_idle_lever_with_no_harness_wakes_for_nothing() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    svc.on_wake(&mut log);
    assert_eq!(handle.spawns(), 0);
    assert_eq!(svc.poll_timeout_ms(), -1);
}

fn assignment_catalog(model: &str, modes: &[&str]) -> ModelCatalog {
    let mut catalog = one_model_catalog(model);
    catalog.modes = modes.iter().map(|id| (*id).into()).collect();
    catalog.efforts.insert(
        model.into(),
        vec![EffortOption {
            id: "high".into(),
            name: "High".into(),
        }],
    );
    catalog
}

fn one_model_catalog(id: &str) -> ModelCatalog {
    ModelCatalog {
        efforts: Default::default(),
        switches: Default::default(),
        supported: true,
        models: vec![ModelOption {
            auto_unavailable: false,
            id: id.into(),
            name: id.into(),
            provider: None,
        }],
        default_model: Some(id.into()),
        modes: Vec::new(),
        forbidden: Vec::new(),
        access_source: None,
        requires_mode: false,
    }
}

#[test]
fn a_thread_on_the_person_socket_cannot_browse_or_manage_the_project_list() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sender = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let path = dir.0.join("private");
    for request in [
        json!({"op":"projects","watch":true}),
        json!({"op":"remove-project","project":"p-book"}),
        json!({"op":"set-project-start","project":"p-book","expected":{},"start":{"mode":"ask-first"}}),
        json!({"op":"send","expected_start":{},"cwd":path,"text":"start"}),
        json!({"op":"create-project-copy","project":"p-book","key":"draft"}),
        json!({"op":"project-copies","project":"p-book"}),
        json!({"op":"cancel-project-copy","project":"p-book","key":"draft"}),
        json!({"op":"open-project","path":path,"create":true}),
        json!({"op":"send","text":"start","project":"p-book","cwd":path}),
        json!({"op":"make-project","thread":"t-book","path":path}),
        json!({"op":"add-project-folder","project":"p-book","path":dir.0}),
        json!({"op":"choose-project","project":null,"thread":"t-book"}),
    ] {
        let denied = svc.handle_request_from(1, true, false, Some(sender), &request, &mut log);
        assert_eq!(denied.reply.unwrap()["code"], "unauthorized");
        assert!(denied.broadcasts.is_empty() && denied.subscribe.is_none());
    }
    assert!(!path.exists());
    let list = svc.handle_request(2, true, false, &json!({"op":"projects"}), &mut log);
    assert_eq!(list.reply.unwrap()["projects"], json!([]));
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_thread_cannot_turn_on_a_switch_for_itself_another_thread_or_new_ones() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sender = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    for request in [
        json!({"op":"set-switch","thread":"t-book","switch":"fast","on":true}),
        json!({"op":"send","thread":"t-book","text":"Go","switches":{"fast":true}}),
        json!({"op":"send","text":"Go","switches":{"fast":true}}),
        json!({"op":"set-new-thread","new_thread":{"switches":{"fast":true}}}),
        json!({"op":"launch-thread","plain_talk":true,"switches":{"fast":true}}),
    ] {
        for person_socket in [true, false] {
            let denied = svc.handle_request_from(1, person_socket, false, Some(sender), &request, &mut log);
            let reply = denied.reply.unwrap();
            let refusals: &[&str] = match request["op"].as_str() {
                Some("set-new-thread") => &["invalid-mode", "unsupported"],
                Some("launch-thread") => &["unauthorized", "unsupported"],
                _ => &["unauthorized"],
            };
            assert!(refusals.contains(&reply["code"].as_str().unwrap()), "{request} {reply}");
            assert!(denied.broadcasts.is_empty());
        }
    }
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_thread_cannot_type_the_command_that_turns_a_switch_on() {
    let on = [
        "/effort ultracode on",
        "/effort Ultracode on",
        "/effort ULTRACODE",
        " /effort\tultracode\nON",
        "/fast on",
        "/fast ON",
        "/fast",
        "/FAST on",
    ];
    for (kind, refused, sent) in [
        (
            HarnessKind::ClaudeCode,
            &on[..],
            &["/fast off", "/effort Ultracode OFF", "/effort high"][..],
        ),
        (HarnessKind::Acp, &[][..], &["/fast on"][..]),
    ] {
        let dir = TempDir::new();
        let config = HarnessConfig { kind, ..fake_config() };
        let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
        let send = |text: &str| json!({"op":"send","text":text,"cwd":common::home_dir(),"mode":"full-access"});
        let own = svc.handle_request(1, true, false, &send("one"), &mut log).reply;
        let own = own.unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        let own = own["thread"].as_str().unwrap_or_else(|| panic!("{own}")).to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &own, "main", "full-access");
        let sender = thread_process(&mut svc, &mut log, &dir, &own);
        for (texts, code) in [(refused, "unauthorized"), (sent, "")] {
            for text in texts {
                let request = json!({"op":"send","thread":own,"text":text});
                let outcome = svc.handle_request_from(1, true, false, Some(sender), &request, &mut log);
                let reply = outcome.reply.unwrap_or_default();
                assert_eq!(
                    reply["code"].as_str().unwrap_or_default(),
                    code,
                    "{kind:?} {text:?} {reply}"
                );
            }
        }
    }
}

#[test]
fn only_a_switch_the_model_has_can_be_set_and_a_harness_without_them_says_so() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let send = |text: &str| json!({"op":"send","text":text,"cwd":common::home_dir()});
    let sent = svc
        .handle_request(1, true, false, &send("one"), &mut log)
        .reply
        .unwrap();
    drive_init_and_session(
        &mut svc,
        &handle,
        &mut log,
        sent["thread"].as_str().unwrap(),
        "main",
        "ask-first",
    );
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(one_model_catalog("alpha")),
    });
    svc.on_harness_readable(&mut log);
    for on in [true, false] {
        let mut request = send("two");
        request["model"] = json!("alpha");
        request["switches"] = json!({"fast":on});
        let refused = svc.handle_request(1, true, false, &request, &mut log).reply.unwrap();
        assert_eq!(refused["code"], "invalid-switch", "{refused}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("does not offer the switch fast"),
            "{refused}"
        );
    }
}

#[test]
fn a_thread_on_the_person_socket_cannot_change_delegation() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sender = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let request = json!({"op":"set-delegation","expected":{},"delegation":{"when":"only-when-i-ask"}});
    for proposed in [
        request.clone(),
        json!({"op":"set-project-delegation","expected":[],"projects":[]}),
    ] {
        let denied = svc.handle_request_from(1, true, false, Some(sender), &proposed, &mut log);
        assert_eq!(denied.reply.unwrap()["code"], "unauthorized");
        assert!(denied.broadcasts.is_empty());
    }
    let saved = svc.handle_request(2, true, false, &request, &mut log);
    assert_eq!(saved.reply.unwrap()["reply"], "ok");
    assert_eq!(saved.broadcasts.len(), 1);
    assert_eq!(handle.spawns(), 0);
}

fn project_reply(svc: &mut Service, log: &mut Log, peer_id: u64) -> serde_json::Value {
    project_result(svc, log, peer_id).0
}

fn project_result(
    svc: &mut Service,
    log: &mut Log,
    peer_id: u64,
) -> (serde_json::Value, Vec<crowbar_lever::service::Broadcast>) {
    let deadline = std::time::Instant::now() + LIMIT;
    loop {
        let effects = svc.on_wake(log);
        if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == peer_id) {
            assert_eq!(reply.subscribe.is_some(), reply.message["reply"] == "sent");
            return (reply.message, effects.broadcasts);
        }
        assert!(std::time::Instant::now() < deadline, "missing project reply");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_thread_cannot_change_project_delegation_by_removing_a_harness() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let rules = json!([{"folder":dir.0,"allowed":["fake"]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    let saved = svc
        .handle_request(1, true, false, &set, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(saved["reply"], "ok");
    let sender = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let remove = json!({"op":"remove-instance","id":"fake"});
    let denied = svc.handle_request_from(2, true, false, Some(sender), &remove, &mut log);
    assert_eq!(denied.reply.unwrap()["code"], "unauthorized");
    assert!(denied.broadcasts.is_empty());
    let current = svc
        .handle_request(1, true, false, &json!({"op":"instances"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(current["project_delegation"], rules);
    assert_eq!(current["instances"][0]["id"], "fake");
}

#[test]
fn project_delegation_checks_leave_the_loop_free_and_discard_stale_results() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let send = json!({"op":"send","cwd":dir.0,"text":"work","mode":"full-access"});
    let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "work", "full-access");
    let rules = json!([{"folder":dir.0,"allowed":["fake"]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    let before = svc.wait_poll_fds().len();
    let held = svc.handle_request(2, true, false, &set, &mut log);
    assert!(held.reply.is_none() && held.broadcasts.is_empty());
    assert_eq!(svc.wait_poll_fds().len(), before + 1);
    let stop = json!({"op":"stop","thread":thread,"turn":sent["turn"]});
    assert_eq!(
        svc.handle_request(1, true, false, &stop, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    assert_eq!(project_reply(&mut svc, &mut log, 2)["reply"], "ok");
    let query = json!({"op":"delegate-targets","thread":thread,"instance":"fake"});
    let checking = svc.handle_request(3, false, false, &query, &mut log);
    assert!(checking.reply.is_none() && checking.broadcasts.is_empty());
    let restrict = json!({"op":"set-project-delegation","expected":rules,"projects":[{"folder":dir.0,"allowed":[]}]});
    assert_eq!(
        svc.handle_request(1, true, false, &restrict, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let stale = project_reply(&mut svc, &mut log, 3);
    assert_eq!(stale["targets"][0]["status"], "project-unavailable");
    assert_eq!(stale["targets"][0]["models"], json!([]));
    assert!(!stale.to_string().contains(dir.0.to_str().unwrap()));
}

#[test]
fn project_delegation_requires_a_fresh_choice_after_recreation_during_a_folder_check() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let add = json!({"op":"add-instance","instance":{"id":"alpha","name":"Alpha","kind":"acp","program":"example"}});
    let remove = json!({"op":"remove-instance","id":"alpha"});
    let rules = json!([{"folder":dir.0,"allowed":["alpha"]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    assert_eq!(
        svc.handle_request(1, true, false, &add, &mut log).reply.unwrap()["reply"],
        "instance"
    );
    assert!(svc.handle_request(2, true, false, &set, &mut log).reply.is_none());
    assert_eq!(
        svc.handle_request(1, true, false, &remove, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    assert_eq!(
        svc.handle_request(1, true, false, &add, &mut log).reply.unwrap()["reply"],
        "instance"
    );
    let stale = project_reply(&mut svc, &mut log, 2);
    assert_eq!(stale["code"], "refused", "{stale}");
    assert!(svc.handle_request(2, true, false, &set, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 2)["reply"], "ok");
}

#[test]
fn project_delegation_caps_folder_checks_until_disconnected_workers_finish() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":dir.0,"allowed":[]}]});
    for peer in 1..=8 {
        assert!(svc.handle_request(peer, true, false, &set, &mut log).reply.is_none());
        assert_eq!(
            svc.handle_request(peer, true, false, &set, &mut log).reply.unwrap()["code"],
            "refused"
        );
        svc.on_peer_gone(peer);
    }
    assert_eq!(
        svc.handle_request(9, true, false, &set, &mut log).reply.unwrap()["code"],
        "refused"
    );
}

#[test]
fn project_delegation_does_not_save_disconnected_or_outdated_folder_checks() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let rules = json!([{"folder":dir.0,"allowed":[]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    let before = svc.wait_poll_fds().len();
    assert!(svc.handle_request(1, true, false, &set, &mut log).reply.is_none());
    svc.on_peer_gone(1);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while svc.wait_poll_fds().len() > before {
        let effects = svc.on_wake(&mut log);
        assert!(effects.replies.is_empty() && effects.broadcasts.is_empty());
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    for peer in [2, 3] {
        assert!(svc.handle_request(peer, true, false, &set, &mut log).reply.is_none());
    }
    let mut saved = 0;
    let mut refused = 0;
    while saved + refused < 2 {
        for r in svc.on_wake(&mut log).replies {
            saved += usize::from(r.message["reply"] == "ok");
            refused += usize::from(r.message["code"] == "refused");
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!((saved, refused), (1, 1));
}

#[test]
fn project_delegation_follows_the_parent_through_links_and_never_widens_access() {
    use serde_json::Value;
    let dir = TempDir::new();
    let root = dir.0.join("work");
    let nested = root.join("child");
    let other = dir.0.join("workshop");
    let alias = dir.0.join("link");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&nested, &alias).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let mut ask = |request| {
        svc.handle_request(1, true, false, &request, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1))
    };
    let outer = ask(json!({"op":"open-project","path":root}));
    let inner = ask(json!({"op":"open-project","path":alias}));
    assert_eq!(outer["reply"], "project-saved");
    assert_eq!(inner["reply"], "project-saved");
    assert_ne!(outer["project"], inner["project"]);
    let sent = ask(json!({"op":"send","text":"work","cwd":alias,"mode":"full-access"}));
    let thread = sent["thread"].as_str().unwrap();
    let query = json!({"op":"delegate-targets","thread":thread,"instance":"fake","cwd":other});
    let set = |expected: &Value, projects: &Value| json!({"op":"set-project-delegation","expected":expected,"projects":projects});
    let alone = json!([{"folder":other,"allowed":[]}]);
    let limit = json!([{"folder":root,"allowed":[]},{"folder":nested,"allowed":["fake"]}]);
    let allow = json!([{"folder":root,"allowed":["fake"]}]);
    let empty = json!([]);
    let status = |reply: Value| {
        assert!(!reply.to_string().contains(dir.0.to_str().unwrap()));
        assert_eq!(reply["targets"][0]["models"], json!([]));
        reply["targets"][0]["status"].clone()
    };
    let first = ask(set(&empty, &alone));
    assert_eq!(first["reply"], "ok", "{first}");
    assert_eq!(status(ask(query.clone())), "catalog-unknown");
    assert_eq!(ask(set(&alone, &limit))["reply"], "ok");
    assert_eq!(status(ask(query.clone())), "project-restricted");
    assert_eq!(ask(set(&alone, &empty))["code"], "refused");
    assert_eq!(ask(set(&limit, &allow))["reply"], "ok");
    assert_eq!(status(ask(query.clone())), "catalog-unknown");
    let disabled = json!({"disabled":["fake"]});
    assert_eq!(
        ask(json!({"op":"set-delegation","expected":{},"delegation":disabled}))["reply"],
        "ok"
    );
    assert_eq!(status(ask(query.clone())), "delegation-off");
    assert_eq!(
        ask(json!({"op":"set-delegation","expected":disabled,"delegation":{}}))["reply"],
        "ok"
    );
    let too_many: Vec<_> = (0..33)
        .map(|i| json!({"folder":root.join(i.to_string()),"allowed":[]}))
        .collect();
    assert_eq!(
        ask(set(&allow, &json!([{"folder":root.join("absent"),"allowed":[]}])))["code"],
        "project-error"
    );
    for bad in [
        json!(too_many),
        json!([{"folder":"relative","allowed":[]}]),
        json!([{"folder":root.join("../work"),"allowed":[]}]),
        json!([{"folder":root,"allowed":[]},{"folder":root,"allowed":["fake"]}]),
        json!([{"folder":root,"allowed":["bad id"]}]),
        json!([{"folder":root,"allowed":[],"typo":true}]),
        json!([{"folder":root}]),
    ] {
        assert_eq!(ask(set(&allow, &bad))["code"], "invalid-request");
    }
    assert_eq!(
        ask(set(&allow, &json!([{"folder":root,"allowed":["missing"]}])))["code"],
        "no-instance"
    );
    assert_eq!(ask(json!({"op":"instances"}))["project_delegation"], allow);
    std::fs::remove_file(&alias).unwrap();
    assert_eq!(status(ask(query.clone())), "project-unavailable");
    std::os::unix::fs::symlink(&nested, &alias).unwrap();
    let by_link = json!([{"folder": alias,"allowed":[]}]);
    assert_eq!(ask(set(&allow, &by_link))["reply"], "ok");
    assert_eq!(status(ask(query.clone())), "project-restricted");
    let outside = nested.join("outside");
    std::os::unix::fs::symlink(&other, &outside).unwrap();
    for cwd in [&nested, &outside] {
        let parent = ask(json!({"op":"send","cwd":cwd,"text":"work","mode":"full-access"}));
        let read = json!({"op":"delegate-targets","thread":parent["thread"],"instance":"fake"});
        assert_eq!(status(ask(read)), "project-restricted");
    }
    let denied = json!([{"folder":root,"allowed":[]}]);
    assert_eq!(ask(set(&by_link, &denied))["reply"], "ok");
    let through = alias.join("outside");
    let indirect = dir.0.join("indirect");
    std::os::unix::fs::symlink("link/outside", &indirect).unwrap();
    for cwd in [&through, &indirect] {
        let parent = ask(json!({"op":"send","cwd":cwd,"text":"work","mode":"full-access"}));
        let read = json!({"op":"delegate-targets","thread":parent["thread"],"instance":"fake"});
        assert_eq!(status(ask(read)), "project-restricted");
    }
    assert_eq!(ask(set(&denied, &alone))["reply"], "ok");
    std::fs::remove_dir(other).unwrap();
    assert_eq!(status(ask(query.clone())), "project-unavailable");
    assert_eq!(ask(set(&alone, &empty))["reply"], "ok");
    assert_eq!(status(ask(query)), "catalog-unknown");
    assert_eq!(handle.spawns(), 5);
}

#[test]
fn targets_read_the_parent_project_without_starting_work_or_changing_the_pick() {
    let dir = TempDir::new();
    let project = dir.0.to_str().unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let mut ask = |request| svc.handle_request(1, true, false, &request, &mut log).reply.unwrap();
    let sent = ask(json!({"op":"send", "text":"work", "cwd":project, "mode":"full-access"}));
    let thread = sent["thread"].as_str().unwrap();
    let query = json!({"op":"delegate-targets","thread":thread,"instance":"fake","cwd":common::home_dir()});
    let pick = ask(json!({"op":"instances"}))["last_pick"].clone();
    let before = ask(query.clone());
    assert_eq!(before["reply"], "delegate-targets", "{before}");
    assert_eq!(before["targets"][0]["status"], "catalog-unknown");
    assert_eq!(handle.spawns(), 1);
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "work", "full-access");
    finish_turn(&mut svc, &handle, &mut log, thread, 1);
    let read = json!({"op":"models","cwd":project});
    assert!(svc.handle_request(2, true, false, &read, &mut log).reply.is_none());
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(one_model_catalog("other")),
        },
        HarnessEvent::ModelsProbed {
            cwd: project.into(),
            result: Ok(one_model_catalog("local")),
        },
    ]);
    svc.on_harness_readable(&mut log);
    let first = svc.handle_request(1, true, false, &query, &mut log).reply.unwrap();
    assert_eq!(first["targets"][0]["status"], "no-models", "{first}");
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(project, "local"),
        result: Ok(vec![EffortOption {
            id: "high".into(),
            name: "High".into(),
        }]),
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    let spawns = handle.spawns();
    let result = svc.handle_request(1, true, false, &query, &mut log);
    let reply = result.reply.unwrap();
    assert_eq!(reply["thread"], thread);
    assert_eq!(reply["parent_mode"], "full-access");
    let models = json!([{"id":"local","efforts":["high"]}]);
    assert_eq!(
        reply["targets"],
        json!([{
            "instance":"fake","name":"Fake","status":"available","access":"parent","mode":"full-access",
            "allows":"Can change files and run commands with network access. The harness can contact its provider.",
            "messages":false,"models":models,
            "read_only":{"status":"unverified","access":[],"messages":false,"models":models}
        }])
    );
    assert!(result.broadcasts.is_empty());
    assert!(result.subscribe.is_none());
    assert!(handle.take_calls().is_empty());
    assert_eq!(handle.spawns(), spawns);
    for (supported, status) in [(true, "no-models"), (false, "no-model-selection")] {
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: project.into(),
            result: Ok(ModelCatalog {
                efforts: Default::default(),
                switches: Default::default(),
                supported,
                models: vec![],
                default_model: None,
                modes: vec![],
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
            }),
        });
        svc.on_harness_readable(&mut log);
        let checked = svc.handle_request(1, true, false, &query, &mut log).reply.unwrap();
        assert_eq!(checked["targets"][0]["status"], status);
        assert_eq!(checked["targets"][0]["models"], json!([]));
    }
    let mut ask = |request| svc.handle_request(1, true, false, &request, &mut log).reply.unwrap();
    assert_eq!(ask(json!({"op":"instances"}))["last_pick"], pick);
    assert_eq!(ask(json!({"op":"list"}))["threads"].as_array().unwrap().len(), 1);
    assert_eq!(
        ask(json!({"op":"delegate-targets","thread":"absent"}))["code"],
        "no-thread"
    );
    assert_eq!(
        ask(json!({"op":"delegate-targets","thread":thread,"instance":"gone"}))["code"],
        "no-instance"
    );
    assert_eq!(
        ask(json!({"op":"delegate-targets","thread":thread,"instance":""}))["code"],
        "invalid-request"
    );
}

#[test]
fn effort_probes_and_first_turns_use_the_models_own_directory() {
    let dir = TempDir::new();
    let project = dir.0.to_str().unwrap();
    let home = common::home_dir();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let ask = |cwd: &str| json!({"op":"efforts","model":"shared","cwd":cwd});
    for (peer, cwd) in [(1, project), (2, &home)] {
        assert!(
            svc.handle_request(peer, true, false, &ask(cwd), &mut log)
                .reply
                .is_none()
        );
    }
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let calls = handle.take_calls();
    for folder in [project, &home] {
        assert!(calls.iter().any(|call| matches!(call,
            RecordedCall::ProbeEfforts{cwd,model} if cwd == folder && model == "shared"
        )));
    }
    for (peer, cwd, level) in [(2, home.as_str(), "low"), (1, project, "high")] {
        handle.push_event(HarnessEvent::EffortsProbed {
            target: EffortTarget::new(cwd, "shared"),
            result: Ok(vec![EffortOption {
                id: level.into(),
                name: level.into(),
            }]),
        });
        let replies = svc.on_harness_readable(&mut log).replies;
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].peer_id, peer);
        assert_eq!(replies[0].message["efforts"][0]["id"], level);
        let cached = svc
            .handle_request(peer, true, false, &ask(cwd), &mut log)
            .reply
            .unwrap();
        assert_eq!(cached["efforts"][0]["id"], level);
    }
    for (cwd, invalid) in [(project, "low"), (home.as_str(), "high")] {
        let send = json!({"op":"send","text":"hello","cwd":cwd,"model":"shared","effort":invalid});
        let rejected = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        assert_eq!(rejected["code"], "invalid-effort", "{rejected}");
    }
    assert!(handle.take_calls().is_empty());
    let pick = json!({"op":"set-last-pick","last_pick":{"instance":"fake","model":"shared","effort":"low"}});
    let picked = svc.handle_request(1, true, false, &pick, &mut log).reply.unwrap();
    assert_eq!(picked["reply"], "last-pick", "{picked}");
    for (cwd, expected) in [(project, json!(null)), (home.as_str(), json!("low"))] {
        let send = json!({"op":"send","text":"hello","cwd":cwd,"model":"shared","instance":"fake"});
        let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        assert_eq!(sent["reply"], "sent", "{sent}");
        let resume = json!({"op":"resume","thread":sent["thread"]});
        let record = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
        assert_eq!(record["thread"], sent["thread"]);
        assert_eq!(record["effort"], expected);
    }
}

#[test]
fn a_directory_with_its_own_models_is_not_refused_for_the_homes_empty_ones() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let _ = svc.handle_request(1, true, false, &json!({ "op": "models" }), &mut log);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(ModelCatalog {
            efforts: Default::default(),
            switches: Default::default(),
            supported: true,
            models: Vec::new(),
            default_model: None,
            modes: Vec::new(),
            forbidden: Vec::new(),
            access_source: None,
            requires_mode: false,
        }),
    });
    let effects = svc.on_harness_readable(&mut log);
    let home = effects.replies.iter().find(|r| r.peer_id == 1).unwrap();
    assert_eq!(home.message["models"], json!([]));

    let refused = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "hello" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "no-model", "{refused}");

    handle.take_calls();
    let pending = svc.handle_request(2, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    assert!(pending.reply.is_none(), "the project's Models are read, not the home's");
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::ProbeModels { cwd } if *cwd == project)),
        "Models are read in the project directory"
    );
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: project.clone(),
        result: Ok(one_model_catalog("local/coder")),
    });
    let effects = svc.on_harness_readable(&mut log);
    let offered = effects.replies.iter().find(|r| r.peer_id == 2).unwrap();
    assert_eq!(offered.message["default"], "local/coder");
    assert!(
        effects.broadcasts.iter().all(|b| b.message["event"] != "models"),
        "the project's Models are not announced as the instance's"
    );

    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "hello", "cwd": project }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn a_thread_takes_the_default_model_of_its_own_directory() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "first", "cwd": project }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);

    let _ = svc.handle_request(2, true, false, &json!({ "op": "models" }), &mut log);
    let _ = svc.handle_request(2, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(one_model_catalog("home/model")),
        },
        HarnessEvent::ModelsProbed {
            cwd: project.clone(),
            result: Ok(one_model_catalog("project/model")),
        },
    ]);
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "again" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let asked: Vec<String> = handle
        .take_calls()
        .into_iter()
        .filter_map(|c| match c {
            RecordedCall::SetSessionModel { model, .. } => Some(model),
            _ => None,
        })
        .collect();
    assert_eq!(asked, vec!["project/model".to_string()]);
}

#[test]
fn a_model_switch_that_lands_after_its_turn_was_stopped_is_taken_back() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "switch and stop", "model": "m/two" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("m/one".into()),
    });
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::SetSessionModel { turn: Some(1), model, .. } if model == "m/two"
    )));

    let stopped = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "stop", "thread": tid, "turn": 1 }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(stopped["reply"], "ok");

    handle.push_event(HarnessEvent::ModelSet {
        thread_id: tid.clone(),
        turn: Some(1),
        model: "m/two".into(),
        catalog: None,
    });
    svc.on_harness_readable(&mut log);
    let back: Vec<String> = handle
        .take_calls()
        .into_iter()
        .filter_map(|c| match c {
            RecordedCall::SetSessionModel { model, .. } => Some(model),
            _ => None,
        })
        .collect();
    assert_eq!(
        back,
        vec!["m/one".to_string()],
        "the session goes back to the Model the thread had"
    );
    let busy = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "too soon" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(busy["code"], "working", "the thread waits until the session is back");

    handle.push_event(HarnessEvent::ModelSet {
        thread_id: tid.clone(),
        turn: Some(1),
        model: "m/one".into(),
        catalog: None,
    });
    svc.on_harness_readable(&mut log);
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SetSessionModel { .. })),
        "the session, back on its Model, is asked nothing more"
    );
    let resumed = svc
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    assert!(
        resumed.get("model").is_none(),
        "the stopped switch is not saved: {resumed}"
    );
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "after" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn switches_chosen_for_a_new_model_stay_recorded_while_the_session_has_none_yet() {
    for stops in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let mut catalog = one_model_catalog("m/two");
        let fast = SwitchInfo {
            id: "fast".into(),
            name: "Fast".into(),
            description: String::new(),
        };
        catalog.switches.insert("m/two".into(), vec![fast]);
        svc.handle_request(1, true, false, &json!({"op":"models"}), &mut log);
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(catalog),
        });
        svc.on_harness_readable(&mut log);
        let send = json!({"op":"send","text":"switch","model":"m/two","switches":{"fast":true}});
        let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        let tid = sent["thread"].as_str().unwrap().to_string();
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::SessionReady {
            thread_id: tid.clone(),
            session_id: "s-1".into(),
            afresh: false,
            catalog: None,
            current_model: Some("m/one".into()),
        });
        svc.on_harness_readable(&mut log);
        assert_eq!(models_asked(&handle), ["m/two"]);
        handle.forget_session_model("s-1");
        if stops {
            let stop = json!({"op":"stop","thread":tid,"turn":1});
            let stopped = svc.handle_request(1, true, false, &stop, &mut log).reply.unwrap();
            assert_eq!(stopped["reply"], "ok");
        }
        handle.push_event(HarnessEvent::SwitchesChanged {
            thread_id: tid.clone(),
            typed: false,
            note: None,
        });
        svc.on_harness_readable(&mut log);
        let resume = json!({"op":"resume","thread":tid});
        let record = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
        assert_eq!(record["switches"], json!({"fast":true}), "{stops} {record}");
        if stops {
            for model in ["m/two", "m/one"] {
                handle.set_session_model("s-1", model);
                handle.push_event(HarnessEvent::ModelSet {
                    thread_id: tid.clone(),
                    turn: Some(1),
                    model: model.into(),
                    catalog: None,
                });
                svc.on_harness_readable(&mut log);
            }
            let record = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
            assert_ne!(record["switches"]["fast"], true, "{record}");
        }
    }
}

#[test]
fn a_model_switch_taken_back_once_is_not_taken_back_again() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "switch and stop", "model": "m/two" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("m/one".into()),
    });
    svc.on_harness_readable(&mut log);
    let _ = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "stop", "thread": tid, "turn": 1 }),
        &mut log,
    );
    handle.push_event(HarnessEvent::ModelSet {
        thread_id: tid.clone(),
        turn: Some(1),
        model: "m/two".into(),
        catalog: None,
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    handle.push_event(HarnessEvent::ModelSet {
        thread_id: tid.clone(),
        turn: Some(1),
        model: "m/three".into(),
        catalog: None,
    });
    svc.on_harness_readable(&mut log);
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SetSessionModel { .. })),
        "a revert the harness answered with another Model is not tried again"
    );
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "after" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "the thread is released: {sent}");
}

#[test]
fn a_no_model_answer_after_the_first_turn_was_stopped_leaves_the_thread() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "hello" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let stopped = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "stop", "thread": tid, "turn": 1 }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(stopped["reply"], "ok");

    handle.push_event(HarnessEvent::SessionFailed {
        thread_id: tid.clone(),
        turn: 1,
        failure: "No models are available".into(),
        no_models: true,
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects.broadcasts.iter().all(|b| b.message["event"] != "deleted"),
        "a stopped thread is not deleted"
    );
    let list = svc
        .handle_request(1, true, false, &json!({ "op": "list" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(list["threads"].as_array().unwrap().len(), 1, "{list}");
}

#[test]
fn a_directory_whose_models_could_not_be_read_leaves_the_others_waiters_answered() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let _ = svc.handle_request(1, true, false, &json!({ "op": "models" }), &mut log);
    let _ = svc.handle_request(2, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: project.clone(),
            result: Err("The project's provider is broken.".into()),
        },
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(one_model_catalog("home/model")),
        },
    ]);
    let effects = svc.on_harness_readable(&mut log);
    let home = effects.replies.iter().find(|r| r.peer_id == 1).unwrap();
    assert_eq!(home.message["reply"], "models", "{}", home.message);
    assert_eq!(home.message["default"], "home/model");
    let project_reply = effects.replies.iter().find(|r| r.peer_id == 2).unwrap();
    assert_eq!(
        project_reply.message["code"], "harness-error",
        "{}",
        project_reply.message
    );
}

#[test]
fn models_read_again_after_a_sign_in_forget_every_directory() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "keep a harness" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "s-1", "ask-first");
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);

    let _ = svc.handle_request(1, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: project.clone(),
            result: Ok(one_model_catalog("project/model")),
        },
    ]);
    svc.on_harness_readable(&mut log);

    let _ = svc.handle_request(1, true, false, &json!({ "op": "models" }), &mut log);
    let _ = svc.handle_request(2, true, false, &json!({ "op": "models", "refresh": true }), &mut log);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(one_model_catalog("home/model")),
    });
    svc.on_harness_readable(&mut log);

    let models = svc.handle_request(3, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    assert!(
        models.reply.is_none(),
        "the project's Models are read again after the sign-in: {:?}",
        models.reply
    );
}

#[test]
fn a_projects_own_model_does_not_count_as_models_seen() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "hello", "cwd": project }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("project/model".into()),
    });
    svc.on_harness_readable(&mut log);

    let store = Store::open(&db_path, unix_now()).unwrap();
    assert!(!store.instance_provider_models_seen("fake").unwrap());
}

fn stopped_switch_reverting(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log) -> String {
    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "switch and stop", "model": "m/two" }),
            log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("m/one".into()),
    });
    svc.on_harness_readable(log);
    let _ = svc.handle_request(1, true, false, &json!({ "op": "stop", "thread": tid, "turn": 1 }), log);
    handle.take_calls();
    handle.push_event(HarnessEvent::ModelSet {
        thread_id: tid.clone(),
        turn: Some(1),
        model: "m/two".into(),
        catalog: None,
    });
    svc.on_harness_readable(log);
    tid
}

fn models_asked(handle: &FakeHarnessHandle) -> Vec<String> {
    handle
        .take_calls()
        .into_iter()
        .filter_map(|c| match c {
            RecordedCall::SetSessionModel { model, .. } => Some(model),
            _ => None,
        })
        .collect()
}

#[test]
fn a_refused_switch_back_is_not_tried_again_and_frees_the_thread() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let tid = stopped_switch_reverting(&mut svc, &handle, &mut log);
    assert_eq!(models_asked(&handle), vec!["m/one".to_string()]);

    handle.push_event(HarnessEvent::ModelSetFailed {
        thread_id: tid.clone(),
        turn: Some(1),
        message: "unknown model".into(),
    });
    svc.on_harness_readable(&mut log);
    assert!(
        models_asked(&handle).is_empty(),
        "a refused switch-back is not tried again"
    );
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "after" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn a_switch_back_the_harness_never_answers_ends_it_and_frees_the_thread() {
    let dir = TempDir::new();
    let handle = FakeHarnessHandle::new(full_capabilities());
    let mut log = Log::open(dir.0.join("lever.log")).unwrap();
    let limit = Duration::from_millis(200);
    let mut svc = Service::new(
        Store::open(&dir.0.join("lever.db"), unix_now()).unwrap(),
        Some(fake_config()),
        Box::new(handle.factory()),
        None,
        None,
        dir.0.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        limit,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    let tid = stopped_switch_reverting(&mut svc, &handle, &mut log);
    assert_eq!(models_asked(&handle), ["m/one"]);
    let after = json!({ "op": "send", "thread": tid, "text": "after" });
    let busy = svc.handle_request(1, true, false, &after, &mut log).reply.unwrap();
    assert_eq!(busy["code"], "working", "{busy}");
    let wait = svc.poll_timeout_ms();
    assert!((0..=200).contains(&wait), "Lever wakes for the overdue answer: {wait}");
    std::thread::sleep(limit);
    svc.on_wake(&mut log);
    let calls = handle.take_calls();
    assert!(calls.contains(&RecordedCall::KilledTree), "{calls:?}");
    let resume = json!({ "op": "resume", "thread": tid });
    let record = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
    assert!(record.get("model").is_none(), "{record}");
    let sent = svc.handle_request(1, true, false, &after, &mut log).reply.unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn a_switch_the_harness_reports_before_answering_is_still_taken_back() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "switch and stop", "model": "m/two" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("m/one".into()),
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: tid.clone(),
        catalog: None,
        current_model: Some("m/two".into()),
        current_mode: None,
        effort_changed: false,
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    let _ = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "stop", "thread": tid, "turn": 1 }),
        &mut log,
    );
    handle.push_event(HarnessEvent::ModelSet {
        thread_id: tid.clone(),
        turn: Some(1),
        model: "m/two".into(),
        catalog: None,
    });
    svc.on_harness_readable(&mut log);
    assert_eq!(models_asked(&handle), vec!["m/one".to_string()]);
}

fn command_request(thread: &str, handle: u64) -> HarnessEvent {
    HarnessEvent::PermissionRequested {
        thread_id: thread.into(),
        harness_subagent_id: None,
        subagent_title: None,
        handle,
        harness_call_id: format!("command-{handle}"),
        kind: Some("command".into()),
        title: "printf ready".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow".into()), ("no".into(), "Deny".into())],
        questions: Vec::new(),
    }
}

fn asks_the_person(effects: &crowbar_lever::service::Effects) -> bool {
    effects
        .broadcasts
        .iter()
        .any(|event| event.message["event"] == "request")
}

fn permission_answers(handle: &FakeHarnessHandle) -> Vec<(u64, Option<String>)> {
    handle
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::AnswerPermission { handle, answer } => Some((handle, answer)),
            _ => None,
        })
        .collect()
}

#[test]
fn mentioning_the_wait_tool_does_not_refuse_an_unrelated_request() {
    for (kind, title) in [
        ("command", "Find uses of crowbar_set_wait"),
        ("search", "Grep crowbar_set_wait"),
        ("read", "crowbar/set_wait"),
        ("edit", "set_wait"),
        ("question", "Tell me about crowbar_set_wait"),
    ] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let send = json!({"op":"send","text":"check the tool","mode":"ask-first"});
        let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        let thread = sent["thread"].as_str().unwrap();
        drive_init_and_session(&mut svc, &handle, &mut log, thread, "main", "ask-first");
        handle.push_event(HarnessEvent::PermissionRequested {
            thread_id: thread.into(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: 1,
            harness_call_id: "lookup".into(),
            kind: Some(kind.into()),
            title: title.into(),
            detail: Some("rg crowbar_set_wait lever/src".into()),
            path: None,
            answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())],
            questions: Vec::new(),
        });
        let effects = svc.on_harness_readable(&mut log);
        assert!(asks_the_person(&effects), "{kind} {title}");
        assert!(permission_answers(&handle).is_empty());
    }
}

#[test]
fn lever_answers_a_request_only_when_the_saved_confirmed_and_chosen_modes_agree() {
    const FULL: &str = "full-access";
    for saved in ["ask-first", FULL] {
        for confirmed in ["ask-first", "accept-edits", FULL] {
            for covered in ["ask-first", FULL] {
                for change in [None, Some("mode"), Some("model"), Some("refused")] {
                    let case = format!("{saved} {confirmed} {covered} {change:?}");
                    let dir = TempDir::new();
                    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
                    handle.cover_requests_in(covered);
                    let send = json!({"op":"send","text":"go","mode":saved});
                    let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
                    let thread = sent["thread"].as_str().unwrap().to_owned();
                    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", saved);
                    handle.push_event(HarnessEvent::PromptFinished {
                        thread_id: thread.clone(),
                        turn: 1,
                        outcome: TurnOutcome::Done,
                    });
                    svc.on_harness_readable(&mut log);
                    let set =
                        |field: &str, value: &str| json!({"op":format!("set-{field}"),"thread":thread,field:value});
                    match change {
                        Some("model") => {
                            let asked = svc.handle_request(2, true, false, &set("model", "m/two"), &mut log);
                            assert!(asked.reply.is_none(), "{case} {:?}", asked.reply);
                        }
                        Some(change) => {
                            let asked = svc.handle_request(2, true, false, &set("mode", "plan"), &mut log);
                            assert!(asked.reply.is_none(), "{case} {:?}", asked.reply);
                            if change == "refused" {
                                handle.push_event(HarnessEvent::ModeSetFailed {
                                    thread_id: thread.clone(),
                                    turn: None,
                                    message: "refused".into(),
                                });
                                svc.on_harness_readable(&mut log);
                            }
                        }
                        None => {}
                    }
                    handle.set_session_mode("main", confirmed);
                    handle.take_calls();
                    handle.push_event(command_request(&thread, 5));
                    let asked = asks_the_person(&svc.on_harness_readable(&mut log));
                    let answers = permission_answers(&handle);
                    let allowed = saved == confirmed && saved == covered && matches!(change, None | Some("refused"));
                    assert_eq!(asked, !allowed, "{case}");
                    assert_eq!(
                        answers,
                        vec![(5, Some("once".to_owned())); usize::from(allowed)],
                        "{case}"
                    );
                }
            }
        }
    }
}

#[test]
fn full_access_answers_only_once_the_turns_session_model_effort_and_mode_are_set() {
    const FULL: &str = "full-access";
    for step in ["session", "model", "effort", "mode"] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        handle.cover_requests_in(FULL);
        let send = json!({"op":"send","text":"go","mode":FULL,"model":"m/two","effort":"high"});
        let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_harness_start(&mut svc, &mut log, &thread);
        let at = |name: &str, before: &'static str, after: &'static str| if step == name { before } else { after };
        handle.set_session_mode("main", at("mode", "ask-first", FULL));
        let option = |id: &str| EffortOption {
            id: id.into(),
            name: id.into(),
        };
        handle.set_session_effort(
            "main",
            EffortSelector {
                current: at("effort", "low", "high").into(),
                options: vec![option("low"), option("high")],
            },
        );
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        let ready = HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: "main".into(),
            afresh: false,
            catalog: None,
            current_model: Some(at("model", "m/one", "m/two").into()),
        };
        let confirmed = if step == "session" {
            ready
        } else {
            handle.push_event(ready);
            svc.on_harness_readable(&mut log);
            match step {
                "model" => HarnessEvent::ModelSet {
                    thread_id: thread.clone(),
                    turn: Some(1),
                    model: "m/two".into(),
                    catalog: None,
                },
                "effort" => HarnessEvent::EffortSet {
                    thread_id: thread.clone(),
                    turn: 1,
                },
                _ => HarnessEvent::ModeSet {
                    thread_id: thread.clone(),
                    turn: Some(1),
                },
            }
        };
        let prompted = |handle: &FakeHarnessHandle| {
            handle
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
        };
        assert!(!prompted(&handle), "{step}");
        handle.push_events([command_request(&thread, 5), confirmed]);
        assert!(asks_the_person(&svc.on_harness_readable(&mut log)), "{step}");
        assert_eq!(permission_answers(&handle), [], "{step}");
        assert!(prompted(&handle), "{step}");
        handle.push_event(command_request(&thread, 6));
        assert!(!asks_the_person(&svc.on_harness_readable(&mut log)), "{step}");
        assert_eq!(permission_answers(&handle), [(6, Some("once".to_owned()))], "{step}");
    }
}

#[test]
fn a_mode_reported_during_a_move_is_saved_for_the_session_it_came_from() {
    for (session, target, before_move) in [("fake", "other", "plan"), ("other", "fake", "full-access")] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
        let send = json!({"op":"send","text":"go","mode":"full-access"});
        let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "full-access");
        handle.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        svc.on_harness_readable(&mut log);
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "UPDATE threads SET session_instance=?1, harness_instance=?2, mode='ask-first',
             pre_move_harness_name='Source', pre_move_mode='full-access' WHERE id=?3",
            [session, target, &thread],
        )
        .unwrap();
        handle.push_event(HarnessEvent::CatalogUpdated {
            thread_id: thread.clone(),
            catalog: None,
            current_model: None,
            current_mode: Some("plan".into()),
            effort_changed: false,
        });
        svc.on_harness_readable(&mut log);
        let saved: (String, String) = db
            .query_row(
                "SELECT mode, pre_move_mode FROM threads WHERE id=?1",
                [&thread],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(saved, ("ask-first".into(), before_move.into()), "{session} to {target}");
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_set_model_while_a_new_threads_session_opens_is_answered_and_holds_nothing() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(1, true, false, &json!({ "op": "send", "text": "hello" }), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let set = svc.handle_request(
        2,
        true,
        false,
        &json!({ "op": "set-model", "thread": tid, "model": "m/two" }),
        &mut log,
    );
    assert_eq!(set.reply.unwrap()["code"], "working");

    handle.push_event(HarnessEvent::SessionFailed {
        thread_id: tid.clone(),
        turn: 1,
        failure: "No models are available".into(),
        no_models: true,
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects.replies.iter().all(|r| r.peer_id != 2),
        "nothing more is owed to the set-model"
    );
    assert!(effects.broadcasts.iter().any(|b| b.message["event"] == "deleted"));
    let list = svc
        .handle_request(1, true, false, &json!({ "op": "list" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(list["threads"], json!([]), "{list}");
}

#[test]
fn an_empty_directorys_models_are_read_again_and_the_homes_are_kept() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let _ = svc.handle_request(1, true, false, &json!({ "op": "models" }), &mut log);
    let _ = svc.handle_request(2, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_events([
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(one_model_catalog("home/model")),
        },
        HarnessEvent::ModelsProbed {
            cwd: project.clone(),
            result: Ok(ModelCatalog {
                efforts: Default::default(),
                switches: Default::default(),
                supported: true,
                models: Vec::new(),
                default_model: None,
                modes: Vec::new(),
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
            }),
        },
    ]);
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    let again = svc.handle_request(3, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    assert!(again.reply.is_none());
    let calls = handle.take_calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, RecordedCall::ProbeModels { cwd } if *cwd == project)),
        "{calls:?}"
    );
    assert!(
        !calls.iter().any(|c| matches!(c, RecordedCall::Stopped)),
        "the probe harness is not restarted: {calls:?}"
    );
    let home = svc
        .handle_request(4, true, false, &json!({ "op": "models" }), &mut log)
        .reply
        .expect("the home's Models are still known");
    assert_eq!(home["default"], "home/model");
}

#[test]
fn a_model_picked_at_home_gives_way_to_a_projects_own_default() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let picked = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "set-last-pick", "last_pick": { "instance": "fake", "model": "home/a" } }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(picked["reply"], "last-pick", "{picked}");
    let _ = svc.handle_request(2, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: project.clone(),
            result: Ok(one_model_catalog("project/b")),
        },
    ]);
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "hello", "cwd": project }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("project/b".into()),
    });
    svc.on_harness_readable(&mut log);
    assert!(
        models_asked(&handle).is_empty(),
        "the thread runs on the project's Model"
    );
    let resumed = svc
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    assert_eq!(resumed["model"], "project/b", "{resumed}");
}

#[test]
fn a_threads_own_model_is_kept_though_its_directory_does_not_list_it() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "first", "cwd": project, "model": "old/model" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("old/model".into()),
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);

    let _ = svc.handle_request(2, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: project.clone(),
            result: Ok(one_model_catalog("project/b")),
        },
    ]);
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "again" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(
        models_asked(&handle).is_empty(),
        "the thread is not moved to another Model"
    );
    let resumed = svc
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    assert_eq!(resumed["model"], "old/model", "{resumed}");
}

#[test]
fn a_new_thread_in_an_unread_directory_takes_its_default_over_a_home_pick() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap().to_string();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let _ = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "set-last-pick", "last_pick": { "instance": "fake", "model": "home/a" } }),
        &mut log,
    );
    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "hello", "cwd": project }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: Some(one_model_catalog("project/b")),
        current_model: Some("project/b".into()),
    });
    svc.on_harness_readable(&mut log);
    let calls = handle.take_calls();
    assert!(
        !calls.iter().any(|c| matches!(c, RecordedCall::SetSessionModel { .. })),
        "{calls:?}"
    );
    let resumed = svc
        .handle_request(1, true, false, &json!({ "op": "resume", "thread": tid }), &mut log)
        .reply
        .unwrap();
    assert_eq!(resumed["model"], "project/b", "{resumed}");
}

#[test]
fn an_empty_list_with_no_other_directorys_models_restarts_the_probe_harness() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let _ = svc.handle_request(1, true, false, &json!({ "op": "models" }), &mut log);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(ModelCatalog {
            efforts: Default::default(),
            switches: Default::default(),
            supported: true,
            models: Vec::new(),
            default_model: None,
            modes: Vec::new(),
            forbidden: Vec::new(),
            access_source: None,
            requires_mode: false,
        }),
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    let again = svc.handle_request(2, true, false, &json!({ "op": "models" }), &mut log);
    assert!(again.reply.is_none());
    let calls = handle.take_calls();
    assert!(
        calls.iter().any(|c| matches!(c, RecordedCall::Stopped)),
        "the idle probe harness is started again: {calls:?}"
    );
}

#[test]
fn a_switch_that_lands_on_the_saved_model_after_a_stop_is_kept() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

    let tid = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "text": "first", "model": "m/b" }),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: Some("m/b".into()),
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: tid.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    handle.set_session_model("s-1", "m/a");
    svc.on_harness_readable(&mut log);
    handle.take_calls();

    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "again" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(models_asked(&handle), vec!["m/b".to_string()]);
    let _ = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "stop", "thread": tid, "turn": 2 }),
        &mut log,
    );
    handle.push_event(HarnessEvent::ModelSet {
        thread_id: tid.clone(),
        turn: Some(2),
        model: "m/b".into(),
        catalog: None,
    });
    svc.on_harness_readable(&mut log);
    assert!(
        models_asked(&handle).is_empty(),
        "the session is on the thread's saved Model, so it is not switched back"
    );
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": tid, "text": "after" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn a_model_a_new_thread_gave_way_from_is_still_the_persons_pick() {
    for (warm, named) in [(true, false), (false, false), (true, true), (false, true)] {
        let dir = TempDir::new();
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let project = project.to_str().unwrap().to_string();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);

        let _ = svc.handle_request(
            1,
            true,
            false,
            &json!({ "op": "set-last-pick", "last_pick": { "instance": "fake", "model": "home/a", "effort": "high" } }),
            &mut log,
        );
        if warm {
            let _ = svc.handle_request(2, true, false, &json!({ "op": "models", "cwd": project }), &mut log);
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable(&mut log);
            handle.push_event(HarnessEvent::ModelsProbed {
                cwd: project.clone(),
                result: Ok(one_model_catalog("project/b")),
            });
            svc.on_harness_readable(&mut log);
        }
        let tid = svc
            .handle_request(
                1,
                true,
                false,
                &if named {
                    json!({ "op": "send", "text": "hello", "cwd": project, "instance": "fake" })
                } else {
                    json!({ "op": "send", "text": "hello", "cwd": project })
                },
                &mut log,
            )
            .reply
            .unwrap()["thread"]
            .as_str()
            .unwrap()
            .to_string();
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::SessionReady {
            thread_id: tid.clone(),
            session_id: "s-1".into(),
            afresh: false,
            catalog: Some(one_model_catalog("project/b")),
            current_model: Some("project/b".into()),
        });
        svc.on_harness_readable(&mut log);

        let resumed = svc
            .handle_request(1, true, false, &json!({ "op": "resume", "thread": tid }), &mut log)
            .reply
            .unwrap();
        assert_eq!(resumed["model"], "project/b", "warm {warm}, named {named}: {resumed}");
        let instances = svc
            .handle_request(1, true, false, &json!({ "op": "instances" }), &mut log)
            .reply
            .unwrap();
        assert_eq!(
            instances["last_pick"]["model"], "home/a",
            "warm {warm}, named {named}: {instances}"
        );
        assert_eq!(
            instances["last_pick"]["effort"], "high",
            "warm {warm}, named {named}: {instances}"
        );
    }
}

fn assigned_turn(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, rusqlite::Connection, String) {
    assigned_turn_with(|caps| build_service(dir, caps, None))
}

fn folder_identity(path: &std::path::Path) -> String {
    crowbar_protocol::lever::DirectoryIdentity::at(path).unwrap().0
}

fn assigned_turn_with(
    build: impl FnOnce(HarnessCapabilities) -> (Service, FakeHarnessHandle, Log, PathBuf),
) -> (Service, FakeHarnessHandle, Log, rusqlite::Connection, String) {
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc, handle, mut log, db_path) = build(caps);
    let thread = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"Private brief","mode":"ask-first"}),
            &mut log,
        )
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s-review", "ask-first");
    let db = rusqlite::Connection::open(db_path).unwrap();
    db.pragma_update(None, "synchronous", "NORMAL").unwrap();
    db.execute_batch(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('parent','fake','Fake','ask-first','Plan','/tmp',1,1);
         INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at)
           VALUES ('parent',1,'Question','done',1,2);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at,folder_id)
         VALUES ('group','parent',1,'key','hash',3,?1)",
        [folder_identity(std::path::Path::new("/tmp"))],
    )
    .unwrap();
    db.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
           VALUES ('check','high',0,1,0,'group',0,'fake','example','/tmp','read-only','files-only','working',3,?1,1)",
        [&thread],
    )
    .unwrap();
    (svc, handle, log, db, thread)
}

fn task_in_parent(svc: &mut Service, log: &mut Log) -> serde_json::Value {
    let reply = svc
        .handle_request(2, true, false, &json!({"op":"tasks","thread":"parent"}), log)
        .reply
        .unwrap();
    assert_eq!(reply["tasks"].as_array().unwrap().len(), 1);
    reply["tasks"][0].clone()
}

fn task_events(svc: &mut Service, log: &mut Log) -> Vec<serde_json::Value> {
    svc.on_wake(log)
        .broadcasts
        .into_iter()
        .filter(|b| b.message["event"] == "task")
        .map(|b| {
            assert_eq!(b.thread_id, "parent");
            assert_eq!(b.message["thread"], "parent");
            let wire = b.message.to_string();
            assert!(!wire.contains("Private brief"), "{wire}");
            assert!(!wire.contains("Private failure"), "{wire}");
            if b.message["task"]["state"] != "done" {
                assert!(!wire.contains("Private"), "{wire}");
            }
            b.message["task"].clone()
        })
        .collect()
}

#[test]
fn task_outcomes_reach_the_parent_once_with_bounded_excerpt_only() {
    for (outcome, state) in [
        (TurnOutcome::Done, "done"),
        (TurnOutcome::Failed("Private failure".to_owned().into()), "failed"),
        (TurnOutcome::Stopped, "stopped"),
    ] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _db, thread) = assigned_turn(&dir);
        let answer = format!("Private answer {} Secret tail", "x".repeat(200));
        handle.push_events([
            HarnessEvent::TextChunk {
                thread_id: thread.clone(),
                text: answer,
            },
            HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn: 1,
                outcome,
            },
        ]);
        svc.on_harness_readable(&mut log);
        let events = task_events(&mut svc, &mut log);
        let saved = task_in_parent(&mut svc, &mut log);
        assert_eq!(saved["state"], state, "{saved}");
        assert_eq!(saved["child"], json!({"thread":thread,"turn":1}));
        assert!(saved["ended"].is_number());
        if state == "done" {
            let excerpt = saved["excerpt"].as_str().expect("done task carries bounded excerpt");
            assert!(excerpt.starts_with("Private answer "));
            assert!(excerpt.ends_with('…'));
            assert!(!excerpt.contains("Secret tail"));
        } else {
            assert!(saved.get("excerpt").is_none(), "{saved}");
        }
        assert_eq!(events, std::slice::from_ref(&saved));
        assert!(task_events(&mut svc, &mut log).is_empty());
        if state == "failed" {
            let sent = svc
                .handle_request(
                    1,
                    true,
                    false,
                    &json!({"op":"send","thread":thread,"text":"Follow up"}),
                    &mut log,
                )
                .reply
                .unwrap();
            assert_eq!(sent["turn"], 2, "{sent}");
            finish_turn(&mut svc, &handle, &mut log, &thread, 2);
            assert!(task_events(&mut svc, &mut log).is_empty());
            assert_eq!(task_in_parent(&mut svc, &mut log), saved);
        }
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn task_completion_waits_for_both_saved_endings_before_draining_the_queue() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread) = assigned_turn(&dir);
    let queued = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Follow up"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    let _ = handle.take_calls();
    db.execute_batch(
        "CREATE TRIGGER deny_turn BEFORE UPDATE OF state ON turns BEGIN SELECT RAISE(ABORT, 'full'); END;
                      CREATE TRIGGER deny_task BEFORE UPDATE ON tasks BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    for trigger in ["deny_turn", "deny_task"] {
        assert!(task_events(&mut svc, &mut log).is_empty());
        assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "working");
        assert!(
            !handle
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. }))
        );
        assert!((1..=250).contains(&svc.poll_timeout_ms()));
        db.execute_batch(&format!("DROP TRIGGER {trigger};")).unwrap();
    }
    let events = task_events(&mut svc, &mut log);
    let saved = task_in_parent(&mut svc, &mut log);
    assert_eq!(saved["state"], "done");
    assert_eq!(events, [saved]);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. }))
    );
    assert!(task_events(&mut svc, &mut log).is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_completion_waits_for_a_native_helper_and_its_saved_ending() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread) = assigned_turn(&dir);
    let row = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: "worker".into(),
        title: Some("Checker".into()),
        state: Some(state.into()),
        error: None,
        launch: (state == "working").then(Default::default),
    };
    handle.push_event(row("working"));
    svc.on_harness_readable(&mut log);
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "working");
    db.execute_batch("CREATE TRIGGER deny_helper BEFORE UPDATE ON subagents BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .unwrap();
    handle.push_event(row("done"));
    svc.on_harness_readable(&mut log);
    assert!(task_events(&mut svc, &mut log).is_empty());
    db.execute_batch("DROP TRIGGER deny_helper;").unwrap();
    let events = task_events(&mut svc, &mut log);
    let saved = task_in_parent(&mut svc, &mut log);
    assert_eq!(saved["state"], "done");
    assert_eq!(events, [saved]);
    svc.shutdown(&mut log).unwrap();
}

fn buffer_continuation(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread: &str) {
    let worker = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: thread.into(),
        harness_subagent_id: "review-helper".into(),
        title: Some("Check".into()),
        state: Some(state.into()),
        error: None,
        launch: None,
    };
    handle.push_event(worker("working"));
    svc.on_harness_readable(log);
    finish_turn(svc, handle, log, thread, 1);
    assert!(task_events(svc, log).is_empty());
    let titles = (0..7).map(|i| HarnessEvent::TitleUpdated {
        thread_id: thread.into(),
        title: format!("Review {i}"),
    });
    handle.buffer_events(
        thread,
        titles.chain([
            worker("done"),
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: "Private continuation".into(),
            },
        ]),
    );
    assert!(task_events(svc, log).is_empty());
    assert_eq!(svc.poll_timeout_ms(), 0);
}

fn queued_behind_continuation(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread: &str) {
    buffer_continuation(svc, handle, log, thread);
    let effects = svc.on_wake(log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "message" && b.message["turn"] == 2 && b.message["origin"] == "harness")
    );
    let queued = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Follow up"}),
            log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    assert!(task_events(svc, log).is_empty());
}

#[test]
fn task_completion_waits_for_a_harness_continuation_without_replacing_the_assigned_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _db, thread) = assigned_turn(&dir);
    queued_behind_continuation(&mut svc, &handle, &mut log, &thread);
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "working");
    let _ = handle.take_calls();
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    let events = task_events(&mut svc, &mut log);
    let saved = task_in_parent(&mut svc, &mut log);
    assert_eq!(saved["child"], json!({"thread":thread,"turn":1}));
    assert_eq!(saved["state"], "done");
    assert_eq!(events, [saved]);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 3, .. }))
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_completion_waits_for_a_request_and_its_saved_answer() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread) = assigned_turn(&dir);
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: thread.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 77,
        harness_call_id: "check".into(),
        kind: Some("command".into()),
        title: "Run check".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    let requests = svc.on_harness_readable(&mut log);
    let request = requests
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message["request"]
        .clone();
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "working");
    db.execute_batch("CREATE TRIGGER deny_answer BEFORE UPDATE ON requests BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    let answer = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"answer","thread":thread,"request":request,"answer":"once"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(answer["reply"], "ok", "{answer}");
    assert!(task_events(&mut svc, &mut log).is_empty());
    db.execute_batch("DROP TRIGGER deny_answer;").unwrap();
    let events = task_events(&mut svc, &mut log);
    let saved = task_in_parent(&mut svc, &mut log);
    assert_eq!(saved["state"], "done");
    assert_eq!(events, [saved]);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_recovery_preserves_an_unanswered_request_when_shutdown_cannot_save_the_outcome() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread) = assigned_turn(&dir);
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    db.execute(
        "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq)
           VALUES ('ask',?1,1,'command','Check','[]','waiting',1)",
        [&thread],
    )
    .unwrap();
    db.execute_batch("CREATE TRIGGER refuse_outcome BEFORE UPDATE ON tasks BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    svc.shutdown(&mut log).unwrap();
    db.execute_batch("DROP TRIGGER refuse_outcome").unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "interrupted");
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

fn task_delivery(db: &rusqlite::Connection) -> String {
    db.query_row("SELECT delivery FROM task_groups WHERE id='group'", [], |row| {
        row.get(0)
    })
    .unwrap()
}

fn task_cancellations(handle: &FakeHarnessHandle) -> Vec<String> {
    handle
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::CancelSession { session_id } => Some(session_id),
            RecordedCall::SendPrompt { .. } => panic!("Unexpected prompt"),
            _ => None,
        })
        .collect()
}

#[test]
fn attached_work_stops_from_the_idle_parent_without_touching_another_thread() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch("UPDATE task_groups SET delivery='collecting'")
        .unwrap();
    let other = svc
        .handle_request(2, true, false, &json!({"op":"send","text":"Other"}), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &other, "s-other", "ask-first");
    let queued = svc
        .handle_request(
            2,
            true,
            false,
            &json!({"op":"send","thread":child,"text":"Follow up"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    handle.take_calls();
    let stop = svc.handle_request(1, false, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    assert_eq!(task_delivery(&db), "suppressed");
    assert!(
        stop.broadcasts
            .iter()
            .any(|b| b.thread_id == child && b.message["event"] == "queued" && b.message["state"] == "dropped")
    );
    let again = svc
        .handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(again["reply"], "ok");
    assert!(task_cancellations(&handle).iter().all(|s| s == "s-review"));
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let events = task_events(&mut svc, &mut log);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["state"], "stopped");
    assert_eq!(task_delivery(&db), "suppressed");
    assert!(task_cancellations(&handle).is_empty());
    finish_turn(&mut svc, &handle, &mut log, &other, 1);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(
        db.query_row("SELECT state FROM turns WHERE thread_id=?1", [&other], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "done"
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_on_a_later_turn_survives_a_stale_stop_but_not_a_parent_stop() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _db, child) = assigned_turn(&dir);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let saved = task_events(&mut svc, &mut log);
    assert_eq!(saved[0]["state"], "done");
    let send = json!({"op":"send","thread":child,"text":"Follow up"});
    let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
    assert_eq!(sent["turn"], 2, "{sent}");
    let queued = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    handle.take_calls();
    for (id, turn) in [(child.as_str(), 1), ("parent", 2)] {
        let effects = svc.handle_request(1, false, false, &json!({"op":"stop","thread":id,"turn":turn}), &mut log);
        assert_eq!(effects.reply.unwrap()["reply"], "ok");
        assert!(effects.broadcasts.iter().all(|b| b.message["state"] != "dropped"));
        assert!(task_cancellations(&handle).is_empty());
    }
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    assert!(
        stop.broadcasts
            .iter()
            .any(|b| b.thread_id == child && b.message["state"] == "dropped")
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 2);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(task_in_parent(&mut svc, &mut log), saved[0]);
    assert!(task_cancellations(&handle).is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_stops_even_when_lever_cannot_save_the_hold_yet() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch(
        "UPDATE task_groups SET delivery='collecting';
      CREATE TRIGGER refuse_hold BEFORE UPDATE OF delivery ON task_groups BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    handle.take_calls();
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    assert_eq!(stop.reply.unwrap()["code"], "storage-error");
    assert_eq!(task_delivery(&db), "collecting");
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert!((1..=250).contains(&svc.poll_timeout_ms()));
    db.execute_batch("DROP TRIGGER refuse_hold").unwrap();
    let events = task_events(&mut svc, &mut log);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["state"], "stopped");
    assert_eq!(task_delivery(&db), "suppressed");
    svc.shutdown(&mut log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_eq!(task_delivery(&db), "suppressed");
    assert_eq!(task_in_parent(&mut svc, &mut log), events[0]);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_is_stopped_on_archive_and_the_parent_waits_for_the_child_before_deletion() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch("UPDATE task_groups SET delivery='collecting'")
        .unwrap();
    handle.take_calls();
    for id in ["parent", child.as_str()] {
        let deleted = svc
            .handle_request(1, true, false, &json!({"op":"delete","thread":id}), &mut log)
            .reply
            .unwrap();
        assert_eq!(deleted["code"], "working", "{deleted}");
    }
    let archived = svc.handle_request(1, true, false, &json!({"op":"archive","thread":"parent"}), &mut log);
    assert_eq!(archived.reply.unwrap()["reply"], "archived");
    assert_eq!(task_delivery(&db), "suppressed");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert_eq!(task_events(&mut svc, &mut log)[0]["state"], "stopped");
    let restored = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"archive","thread":"parent","archived":false}),
        &mut log,
    );
    assert_eq!(restored.reply.unwrap()["archived"], false);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert!(task_cancellations(&handle).is_empty());
    assert_eq!(task_delivery(&db), "suppressed");
    let deleted = svc
        .handle_request(1, true, false, &json!({"op":"delete","thread":"parent"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(deleted["code"], "working");
    let removed = svc.handle_request(1, true, false, &json!({"op":"delete","thread":child}), &mut log);
    assert!(removed.reply.is_none());
    handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: child,
        result: Ok(()),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
    let saved = task_in_parent(&mut svc, &mut log);
    assert_eq!(saved["state"], "stopped");
    assert!(saved.get("child").is_none());
    let deleted = svc
        .handle_request(1, true, false, &json!({"op":"delete","thread":"parent"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(deleted["reply"], "deleted", "{deleted}");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_stops_one_sibling_before_global_stop_reaches_the_rest() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    let [sibling, other] = ["s-sibling", "s-other"].map(|sid| {
        let thread = svc
            .handle_request(2, true, false, &json!({"op":"send","text":"Check"}), &mut log)
            .reply
            .unwrap()["thread"]
            .as_str()
            .unwrap()
            .to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, sid, "ask-first");
        thread
    });
    db.execute_batch("UPDATE task_groups SET delivery='collecting'")
        .unwrap();
    db.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
           VALUES ('second','high',0,1,0,'group',1,'fake','example','/tmp','read-only','files-only','working',3,?1,1)",
        [&sibling],
    )
    .unwrap();
    handle.take_calls();
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":child}), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let events = task_events(&mut svc, &mut log);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["id"], "check");
    assert_eq!(events[0]["state"], "stopped");
    assert_eq!(task_delivery(&db), "collecting");
    let all = svc
        .handle_request(1, false, false, &json!({"op":"stop-all"}), &mut log)
        .reply
        .unwrap();
    let mut expected = [sibling.clone(), other.clone()];
    expected.sort();
    assert_eq!(all["stopped"], json!(expected));
    let mut cancellations = task_cancellations(&handle);
    cancellations.sort();
    assert_eq!(cancellations, ["s-other", "s-sibling"]);
    assert_eq!(task_delivery(&db), "suppressed");
    finish_turn(&mut svc, &handle, &mut log, &sibling, 1);
    finish_turn(&mut svc, &handle, &mut log, &other, 1);
    let events = task_events(&mut svc, &mut log);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["state"], "stopped");
    assert_eq!(events[0]["id"], "second");
    svc.shutdown(&mut log).unwrap();
}

fn task_helper(child: &str, state: &str) -> HarnessEvent {
    HarnessEvent::SubagentUpdated {
        thread_id: child.to_owned(),
        harness_subagent_id: "helper".into(),
        title: Some("Check".into()),
        state: Some(state.into()),
        error: None,
        launch: (state == "working").then(Default::default),
    }
}

fn ask_from_task_helper(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    child: &str,
) -> serde_json::Value {
    handle.push_events([
        task_helper(child, "working"),
        HarnessEvent::PermissionRequested {
            thread_id: child.to_owned(),
            harness_subagent_id: Some("helper".into()),
            subagent_title: None,
            handle: 77,
            harness_call_id: "check".into(),
            kind: Some("command".into()),
            title: "Run check".into(),
            detail: None,
            path: None,
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        },
    ]);
    svc.on_harness_readable(log)
        .broadcasts
        .iter()
        .find(|b| b.message["state"] == "waiting")
        .unwrap()
        .message["request"]
        .clone()
}

#[test]
fn attached_work_stays_stopped_when_a_helper_finishes_and_an_answer_arrives_late() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch("UPDATE task_groups SET delivery='collecting'")
        .unwrap();
    let request = ask_from_task_helper(&mut svc, &handle, &mut log, &child);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(task_events(&mut svc, &mut log).is_empty());
    handle.take_calls();
    let stop = svc.handle_request(1, false, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    assert!(
        stop.broadcasts
            .iter()
            .any(|b| b.message["request"] == request && b.message["state"] == "withdrawn")
    );
    let calls = handle.take_calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::AnswerPermission {
            handle: 77,
            answer: None
        }
    )));
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "helper"))
    );
    let answer = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"answer","thread":child,"request":request,"answer":"once"}),
        &mut log,
    );
    assert_eq!(answer.reply.unwrap()["code"], "no-request");
    handle.push_event(task_helper(&child, "done"));
    svc.on_harness_readable(&mut log);
    assert_eq!(task_events(&mut svc, &mut log)[0]["state"], "stopped");
    assert_eq!(task_delivery(&db), "suppressed");
    assert!(!handle.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::AnswerPermission { answer: Some(_), .. } | RecordedCall::SendPrompt { .. }
    )));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_can_be_stopped_when_the_parent_link_cannot_be_read() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let saved = task_events(&mut svc, &mut log);
    assert_eq!(saved[0]["state"], "done");
    let sent = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"send","thread":child,"text":"Follow up"}),
        &mut log,
    );
    assert_eq!(sent.reply.unwrap()["turn"], 2);
    handle.take_calls();
    db.execute_batch("UPDATE task_groups SET delivery='ready'; ALTER TABLE tasks RENAME TO offline_tasks;")
        .unwrap();
    let earlier = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"stop","thread":"parent","turn":1}),
        &mut log,
    );
    assert_eq!(earlier.reply.unwrap()["code"], "storage-error");
    assert!(task_cancellations(&handle).is_empty());
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    assert_eq!(stop.reply.unwrap()["code"], "storage-error");
    db.execute_batch("ALTER TABLE offline_tasks RENAME TO tasks;").unwrap();
    finish_turn(&mut svc, &handle, &mut log, &child, 2);
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(task_in_parent(&mut svc, &mut log), saved[0]);
    assert_eq!(task_delivery(&db), "suppressed");
    assert!(task_cancellations(&handle).is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_drops_its_queue_even_when_the_first_stop_write_fails() {
    for op in ["stop", "archive"] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
        let send = json!({"op":"send","thread":child,"text":"Follow up"});
        let queued = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        assert_eq!(queued["reply"], "queued");
        db.execute_batch(
            "CREATE TRIGGER refuse_drop BEFORE UPDATE OF state ON queued WHEN NEW.state='dropped'
         BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
        handle.take_calls();
        let stop = svc.handle_request(1, true, false, &json!({"op":op,"thread":"parent"}), &mut log);
        assert_eq!(task_cancellations(&handle), ["s-review"]);
        let reply = stop.reply.unwrap();
        assert_eq!(reply["code"], "storage-error", "{reply}");
        if op == "archive" {
            assert_eq!(reply["thread"], "parent");
            assert!(
                stop.broadcasts
                    .iter()
                    .any(|b| b.message["event"] == "archived" && b.message["archived"] == true)
            );
            db.execute_batch("ALTER TABLE tasks RENAME TO offline_tasks").unwrap();
            let restored = svc.handle_request(
                1,
                true,
                false,
                &json!({"op":"archive","thread":"parent","archived":false}),
                &mut log,
            );
            assert_eq!(restored.reply.unwrap()["archived"], false);
            db.execute_batch("ALTER TABLE offline_tasks RENAME TO tasks").unwrap();
        }
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        let _ = svc.on_wake(&mut log);
        assert!((1..=250).contains(&svc.poll_timeout_ms()));
        assert!(task_cancellations(&handle).is_empty());
        let refused = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        assert_eq!(refused["code"], "storage-error");
        db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
        let wake = svc.on_wake(&mut log);
        assert!(
            wake.broadcasts
                .iter()
                .any(|b| b.thread_id == child && b.message["event"] == "queued" && b.message["state"] == "dropped")
        );
        assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "stopped");
        assert!(task_cancellations(&handle).is_empty());
        let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        assert_eq!(sent["turn"], 2, "{sent}");
        finish_turn(&mut svc, &handle, &mut log, &child, 2);
        assert!(task_events(&mut svc, &mut log).is_empty());
        assert_eq!(
            db.query_row("SELECT count(*) FROM turns WHERE thread_id=?1", [&child], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
        svc.shutdown(&mut log).unwrap();
    }
}

fn attached_wait(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, rusqlite::Connection, String) {
    let (mut svc, handle, mut log, db, first) = assigned_turn(dir);
    finish_turn(&mut svc, &handle, &mut log, &first, 1);
    assert_eq!(task_events(&mut svc, &mut log)[0]["state"], "done");
    let child = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"notification_arrived","repeat":true}),
    );
    db.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
           VALUES ('other','high',0,1,0,'group',1,'fake','example','/tmp','read-only','files-only','done',3,4,?1,1)",
        [&child],
    ).unwrap();
    (svc, handle, log, db, child)
}

#[test]
fn attached_work_holds_a_wait_through_a_failed_write_and_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, _) = attached_wait(&dir);
    db.execute_batch(
        "CREATE TRIGGER refuse_wait BEFORE UPDATE OF held ON waits BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    handle.take_calls();
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(stop.reply.unwrap()["code"], "storage-error");
    notify(&mut svc, &mut log, "Editor");
    svc.on_wake(&mut log);
    assert!(task_cancellations(&handle).is_empty());
    assert!((1..=250).contains(&svc.poll_timeout_ms()));
    db.execute_batch("DROP TRIGGER refuse_wait").unwrap();
    svc.on_wake(&mut log);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    svc.shutdown(&mut log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    notify(&mut svc, &mut log, "Editor");
    svc.on_wake(&mut log);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_keeps_a_saved_stop_when_lever_exits_before_it_can_drop_the_queue() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    let queued = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"send","thread":child,"text":"Do not run"}),
        &mut log,
    );
    assert_eq!(queued.reply.unwrap()["reply"], "queued");
    db.execute_batch(
        "CREATE TRIGGER refuse_drop BEFORE UPDATE OF state ON queued WHEN NEW.state='dropped'
        BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    handle.take_calls();
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(stop.reply.unwrap()["code"], "storage-error");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    drop(svc);
    db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "stopped");
    assert_eq!(
        db.query_row("SELECT state FROM queued WHERE thread_id=?1", [&child], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "dropped"
    );
    svc.on_wake(&mut log);
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_on_a_newer_turn_survives_a_stale_stop_while_its_record_is_unreadable() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let saved = task_events(&mut svc, &mut log);
    let send = json!({"op":"send","thread":child,"text":"Follow up"});
    assert_eq!(
        svc.handle_request(1, true, false, &send, &mut log).reply.unwrap()["turn"],
        2
    );
    let ask = ask_from_task_helper(&mut svc, &handle, &mut log, &child);
    assert_eq!(
        svc.handle_request(1, true, false, &send, &mut log).reply.unwrap()["reply"],
        "queued"
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 2);
    handle.take_calls();
    db.execute_batch("ALTER TABLE threads RENAME TO offline_threads")
        .unwrap();
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":child,"turn":1}), &mut log);
    assert_eq!(stop.reply.unwrap()["code"], "storage-error");
    assert!(stop.broadcasts.iter().all(|b| b.message["state"] != "dropped"));
    assert!(task_cancellations(&handle).is_empty());
    db.execute_batch("ALTER TABLE offline_threads RENAME TO threads")
        .unwrap();
    svc.on_wake(&mut log);
    assert!(
        !db.query_row("SELECT waits_stopped FROM threads WHERE id=?1", [&child], |r| r
            .get::<_, bool>(0))
            .unwrap()
    );
    let answer = svc.handle_request(
        2,
        true,
        false,
        &json!({"op":"answer","thread":child,"request":ask,"answer":"once"}),
        &mut log,
    );
    assert_eq!(answer.reply.unwrap()["reply"], "ok");
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 3, .. }))
    );
    assert_eq!(task_in_parent(&mut svc, &mut log), saved[0]);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_on_the_requested_turn_stops_when_the_parent_record_is_unreadable() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    handle.take_calls();
    db.execute_batch("ALTER TABLE threads RENAME TO offline_threads")
        .unwrap();
    let stop = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"stop","thread":"parent","turn":1}),
        &mut log,
    );
    assert_eq!(stop.reply.unwrap()["code"], "storage-error");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    db.execute_batch("ALTER TABLE offline_threads RENAME TO threads")
        .unwrap();
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert_eq!(task_events(&mut svc, &mut log)[0]["state"], "stopped");
    assert!(
        !db.query_row("SELECT waits_stopped FROM threads WHERE id='parent'", [], |r| r
            .get::<_, bool>(0))
            .unwrap()
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_cannot_wake_after_a_crash_at_the_archive_commit() {
    let dir = TempDir::new();
    let (svc, _, mut log, db, child) = attached_wait(&dir);
    svc.shutdown(&mut log).unwrap();
    let path = dir.0.join("lever.db");
    let store = Store::open(&path, unix_now()).unwrap();
    db.execute(
        "INSERT INTO queued (id,thread_id,turn_number,text,state,created_at)
         SELECT 'later',child_thread,1,'Follow up','queued',8 FROM tasks WHERE id='check'",
        [],
    )
    .unwrap();
    store.archive_thread("parent", true).unwrap();
    drop(store);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    svc.on_wake(&mut log);
    notify(&mut svc, &mut log, "Editor");
    let effects = svc.on_wake(&mut log);
    assert!(effects.broadcasts.iter().all(|b| b.message["origin"] != "wait"));
    assert_eq!(
        db.query_row("SELECT state FROM queued WHERE id='later'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "dropped"
    );
    assert_eq!(handle.spawns(), 0);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    assert!(
        db.query_row("SELECT waits_stopped FROM threads WHERE id=?1", [&child], |r| r
            .get::<_, bool>(0))
            .unwrap()
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn attached_work_waits_to_retry_an_unreadable_queue_without_spinning() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    let send = json!({"op":"send","thread":child,"text":"Follow up"});
    assert_eq!(
        svc.handle_request(1, true, false, &send, &mut log).reply.unwrap()["reply"],
        "queued"
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    handle.take_calls();
    for table in ["queued", "threads"] {
        db.execute_batch(&format!("ALTER TABLE {table} RENAME TO offline"))
            .unwrap();
        svc.on_wake(&mut log);
        let timeout = svc.poll_timeout_ms();
        assert!((1..=250).contains(&timeout), "{table}: {timeout}");
        assert!(task_cancellations(&handle).is_empty());
        db.execute_batch(&format!("ALTER TABLE offline RENAME TO {table}"))
            .unwrap();
    }
    svc.on_wake(&mut log);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. }))
    );
    svc.shutdown(&mut log).unwrap();
}

mod compaction;

#[test]
fn suggestions_require_a_person_for_direct_and_queued_messages() {
    for queued in [false, true] {
        for person in [false, true] {
            let dir = TempDir::new();
            let mut caps = full_capabilities();
            caps.supports_steering = false;
            let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);
            let first = svc
                .handle_request(1, true, false, &json!({"op":"send","text":"first"}), &mut log)
                .reply
                .unwrap();
            let thread = first["thread"].as_str().unwrap();
            drive_init_and_session(&mut svc, &handle, &mut log, thread, "s", "ask-first");
            if !queued {
                finish_turn(&mut svc, &handle, &mut log, thread, 1);
            }
            let send = json!({"op":"send","thread":thread,"text":"Second message"});
            let outcome = if person {
                svc.handle_request(2, true, false, &send, &mut log)
            } else {
                svc.handle_thread_request(2, true, thread, &send, &mut log)
            };
            assert_eq!(outcome.subscribe.as_deref(), person.then_some(thread));
            let reply = outcome.reply.unwrap();
            assert_eq!(reply["reply"], if queued { "queued" } else { "sent" });
            if queued {
                finish_turn(&mut svc, &handle, &mut log, thread, 1);
            }
            assert!(
                handle
                    .calls()
                    .iter()
                    .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 2, .. }))
            );
            finish_turn(&mut svc, &handle, &mut log, thread, 2);
            handle.push_event(HarnessEvent::PromptSuggestion {
                session_id: "s".into(),
                turn: 2,
                text: Some("Show changes".into()),
            });
            let events = svc.on_harness_readable(&mut log);
            assert_eq!(
                events
                    .broadcasts
                    .iter()
                    .any(|b| b.message["event"] == "prompt-suggestion"),
                person,
                "queued={queued}"
            );
        }
    }
}

#[test]
fn suggestions_can_be_withdrawn_during_a_mode_change_on_stop_and_on_project_handoff() {
    for action in ["mode", "stop", "stop-all", "stop-offline", "project"] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
        let first = svc
            .handle_request(1, true, false, &json!({"op":"send","text":"hello"}), &mut log)
            .reply
            .unwrap();
        let thread = first["thread"].as_str().unwrap();
        drive_init_and_session(&mut svc, &handle, &mut log, thread, "s", "ask-first");
        finish_turn(&mut svc, &handle, &mut log, thread, 1);
        let hint = |text| HarnessEvent::PromptSuggestion {
            session_id: "s".into(),
            turn: 1,
            text,
        };
        handle.push_event(hint(Some("Run tests".into())));
        assert!(
            svc.on_harness_readable(&mut log)
                .broadcasts
                .iter()
                .any(|b| b.message["text"] == "Run tests")
        );
        let events = if action == "mode" {
            let mode = svc.handle_request(
                2,
                true,
                false,
                &json!({"op":"set-mode","thread":thread,"mode":"plan"}),
                &mut log,
            );
            assert!(mode.reply.is_none(), "{:?}", mode.reply);
            handle.push_events([
                hint(None),
                HarnessEvent::ModeSet {
                    thread_id: thread.into(),
                    turn: None,
                },
            ]);
            svc.on_harness_readable(&mut log).broadcasts
        } else if action == "project" {
            let request = json!({"op":"make-project","thread":thread,"path":dir.0.join("demo")});
            let moved = svc.handle_request(2, true, false, &request, &mut log);
            assert!(moved.reply.is_none());
            let (message, events) = project_result(&mut svc, &mut log, 2);
            assert_eq!(message["reply"], "project-made");
            events
        } else {
            let offline = (action == "stop-offline").then(|| {
                let db = rusqlite::Connection::open(db_path).unwrap();
                db.execute_batch("ALTER TABLE threads RENAME TO offline_threads")
                    .unwrap();
                db
            });
            let stop = if action != "stop-all" {
                json!({"op":"stop","thread":thread})
            } else {
                json!({"op":"stop-all"})
            };
            let stopped = svc.handle_request(2, false, false, &stop, &mut log);
            if let Some(db) = offline {
                assert_eq!(stopped.reply.unwrap()["code"], "storage-error");
                db.execute_batch("ALTER TABLE offline_threads RENAME TO threads")
                    .unwrap();
            }
            handle.push_event(hint(Some("Too late".into())));
            assert!(
                !svc.on_harness_readable(&mut log)
                    .broadcasts
                    .iter()
                    .any(|b| b.message["event"] == "prompt-suggestion")
            );
            stopped.broadcasts
        };
        assert!(
            events
                .iter()
                .any(|b| b.message["event"] == "prompt-suggestion" && b.message["text"].is_null()),
            "{action}"
        );
        let resume = svc
            .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
            .reply
            .unwrap();
        assert!(resume.get("suggestion").is_none(), "{action}");
    }
}

#[test]
fn finished_assignments_do_not_suppress_future_suggestions_in_the_parent() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _db, child) = assigned_turn(&dir);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert_eq!(task_events(&mut svc, &mut log)[0]["state"], "done");
    let reply = svc
        .handle_request(
            2,
            true,
            false,
            &json!({"op":"send","thread":"parent","text":"Explain the findings"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(reply["turn"], 2, "{reply}");
    drive_init_and_session(&mut svc, &handle, &mut log, "parent", "s-parent", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    handle.push_event(HarnessEvent::PromptSuggestion {
        session_id: "s-parent".into(),
        turn: 2,
        text: Some("Fix the first issue".into()),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "prompt-suggestion" && b.message["thread"] == "parent")
    );
}

#[test]
fn suggestions_are_live_only_after_the_latest_person_turn_succeeds() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let reply = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"hello"}), &mut log)
        .reply
        .unwrap();
    let thread = reply["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "s", "ask-first");
    let update = |turn, text: Option<&str>| HarnessEvent::PromptSuggestion {
        session_id: "s".into(),
        turn,
        text: text.map(str::to_owned),
    };
    let resume = |svc: &mut Service, log: &mut Log| {
        svc.handle_request(1, true, false, &json!({"op":"resume","thread":thread}), log)
            .reply
            .unwrap()
    };
    handle.push_event(update(1, Some("  Run the tests   ")));
    assert!(svc.on_harness_readable(&mut log).broadcasts.is_empty());
    assert!(resume(&mut svc, &mut log).get("suggestion").is_none());
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.into(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let events = svc.on_harness_readable(&mut log).broadcasts;
    let kinds = events
        .iter()
        .map(|e| e.message["event"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(
        kinds.windows(2).any(|pair| pair == ["done", "prompt-suggestion"]),
        "{kinds:?}"
    );
    let snapshot = resume(&mut svc, &mut log);
    assert_eq!(snapshot["suggestion"], json!({"turn":1,"text":"Run the tests"}));
    assert!(!snapshot["turns"].to_string().contains("Run the tests"));
    handle.push_event(update(1, None));
    let withdrawn = svc.on_harness_readable(&mut log);
    assert!(
        withdrawn
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "prompt-suggestion" && b.message["text"].is_null())
    );
    for text in ["…", "hello", "/compact", "one\ntwo"] {
        handle.push_event(update(1, Some(text)));
        assert!(svc.on_harness_readable(&mut log).broadcasts.is_empty());
    }
    handle.push_event(update(1, Some("Explain the output")));
    svc.on_harness_readable(&mut log);
    assert_eq!(resume(&mut svc, &mut log)["suggestion"]["text"], "Explain the output");
    let reply = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Go on"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(reply["turn"], 2);
    handle.push_events([
        update(1, Some("Too late")),
        update(2, Some("Too early")),
        HarnessEvent::PromptFinished {
            thread_id: thread.into(),
            turn: 2,
            outcome: TurnOutcome::Stopped,
        },
    ]);
    assert!(
        !svc.on_harness_readable(&mut log)
            .broadcasts
            .iter()
            .any(|b| b.message["event"] == "prompt-suggestion")
    );
    assert!(resume(&mut svc, &mut log).get("suggestion").is_none());
}

#[test]
fn project_creation_still_registers_the_folder_after_the_client_leaves() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let target = dir.0.join("Book");
    let create = json!({"op":"open-project","path":target,"create":true});
    let before = svc.wait_poll_fds().len();
    assert!(svc.handle_request(1, true, false, &create, &mut log).reply.is_none());
    svc.on_peer_gone(1);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut announced = false;
    while svc.wait_poll_fds().len() > before {
        let effects = svc.on_wake(&mut log);
        assert!(effects.replies.is_empty());
        announced |= effects.broadcasts.iter().any(|b| b.message["event"] == "projects");
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(target.is_dir());
    let list = svc
        .handle_request(2, true, false, &json!({"op":"projects"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(list["projects"][0]["primary"], target.to_str().unwrap());
    assert!(announced);
}

#[test]
fn project_browsing_only_uses_an_ancestor_as_an_initial_suggestion() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let missing = dir.0.join("missing");
    std::fs::write(dir.0.join("chapter"), "original").unwrap();
    let browse = |svc: &mut Service, log: &mut Log, request| {
        svc.handle_request(1, true, false, &request, log)
            .reply
            .unwrap_or_else(|| project_reply(svc, log, 1))
    };
    let initial = browse(&mut svc, &mut log, json!({"op":"list-dirs","path":missing}));
    assert_eq!(initial["path"], dir.0.to_str().unwrap());
    for path in [missing.clone(), dir.0.join("chapter"), missing.join("..")] {
        let reply = browse(&mut svc, &mut log, json!({"op":"list-dirs","path":path,"exact":true}));
        assert_eq!(reply["code"], "project-error", "{reply}");
        assert!(reply.get("path").is_none());
        let message = reply["message"].as_str().unwrap();
        assert!(!message.contains("os error"), "{message}");
        assert!(message.contains("Check the folder"), "{message}");
    }
    assert!(!missing.exists());
}

#[test]
fn only_the_person_can_read_or_change_the_harness_access_file() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sender = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let sent = svc
        .handle_request(1, false, false, &json!({"op":"send","text":"Read this"}), &mut log)
        .reply
        .unwrap();
    let id = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, id, "main", "ask-first");
    let (auth, session) = mcp_credentials(&handle, id);
    for request in [
        json!({"op":"instance-access","id":"work"}),
        json!({"op":"instance-access","id":"work","change":{"choice":"full-access","version":"earlier"}}),
    ] {
        let thread = svc.handle_thread_request(2, true, id, &request, &mut log);
        assert_eq!(thread.reply.unwrap()["code"], "unauthorized");
        assert!(thread.broadcasts.is_empty());
        for (person, tool, code) in [
            (true, false, "unauthorized"),
            (false, false, "unsupported"),
            (false, true, "unsupported"),
        ] {
            let refused = svc.handle_request_from(2, person, tool, Some(sender), &request, &mut log);
            assert_eq!(refused.reply.unwrap()["code"], code);
            assert!(refused.broadcasts.is_empty());
        }
        let tool = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"instance-access","arguments":request});
        let refused = svc.handle_request(3, false, true, &tool, &mut log).reply.unwrap();
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["text"], "Unknown tool: instance-access");
    }
}

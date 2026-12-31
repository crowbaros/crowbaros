// SPDX-License-Identifier: MIT
//! A thread's acts as root (#566): Lever sends them to the root
//! helper tagged with the thread, waits within the turn for the person's
//! answer, parks them past that, sends them again after its restart, and
//! withdraws them on a Stop.

mod recovery;

use crate::common;

use common::fake_harness::FakeHarnessHandle;
use common::fake_root_helper::{Answer, FakeRootHelper, echo, result_of};
use common::{LIMIT, TempDir};
use crowbar_lever::harness::{HarnessCapabilities, HarnessConfig, HarnessEvent};
use crowbar_lever::log::Log;
use crowbar_lever::service::{
    DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service, unix_now,
};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::HarnessKind;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Lever's service on `dir`'s record, with a fake harness, reaching the root
/// helper at `root`.
fn service(dir: &Path, root: &Path) -> (Service, FakeHarnessHandle, Log) {
    let store = Store::open(&dir.join("lever.db"), unix_now()).unwrap();
    service_with_store(dir, root, store)
}

fn service_with_store(dir: &Path, root: &Path, store: Store) -> (Service, FakeHarnessHandle, Log) {
    let log = Log::open(dir.join("lever.log")).unwrap();
    let handle = FakeHarnessHandle::new(HarnessCapabilities {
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
    });
    let cfg = HarnessConfig {
        id: "fake".into(),
        name: "Fake".into(),
        program: "fake-harness".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut svc = Service::new(
        store,
        Some(cfg),
        Box::new(handle.factory()),
        None,
        None,
        dir.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    svc.set_root_helper_socket(root.to_path_buf());
    (svc, handle, log)
}

/// A thread with a turn working, and the MCP bridge's credentials for it.
struct Turn {
    thread: String,
    auth: String,
    session: String,
}

fn working_turn(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log) -> Turn {
    let sent = svc.handle_request(1, true, false, &json!({ "op": "send", "text": "install ripgrep" }), log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
    handle.set_session_mode("s-root", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "s-root".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc.on_harness_readable(log);
    let servers = handle.mcp_servers_for(&thread);
    let env = |key: &str| {
        servers[0]
            .env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    Turn {
        auth: env(crowbar_lever::mcp::ENV_MCP_AUTH),
        session: env(crowbar_lever::mcp::ENV_MCP_SESSION),
        thread,
    }
}

const PEER: u64 = 77;

fn call(svc: &mut Service, log: &mut Log, turn: &Turn, tool: &str, arguments: Value) -> Option<Value> {
    svc.handle_request(
        PEER,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": turn.auth,
            "session": turn.session,
            "tool": tool,
            "arguments": arguments,
        }),
        log,
    )
    .reply
}

/// Wakes Lever until the tool call is answered.
fn answer_of_call(svc: &mut Service, log: &mut Log) -> Value {
    let deadline = Instant::now() + LIMIT;
    loop {
        let woke = svc.on_wake(log);
        if let Some(reply) = woke.replies.into_iter().find(|r| r.peer_id == PEER) {
            return reply.message;
        }
        assert!(Instant::now() < deadline, "the tool was never answered");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Wakes Lever until the record holds a message waiting for the thread.
fn queued_message(svc: &mut Service, log: &mut Log, dir: &Path, thread: &str) -> String {
    let deadline = Instant::now() + LIMIT;
    loop {
        svc.on_wake(log);
        let store = Store::open(&dir.join("lever.db"), unix_now()).unwrap();
        if let Some((_, queued)) = store.queued_of(thread, false).unwrap().into_iter().next() {
            assert!(!queued.from_person);
            return queued.text;
        }
        assert!(Instant::now() < deadline, "no message waits for the thread");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Wakes Lever until it begins the thread's next turn with the answer, and
/// returns the prompt the harness was sent.
fn next_turn_prompt(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread: &str) -> String {
    use common::fake_harness::RecordedCall;
    let deadline = Instant::now() + LIMIT;
    let (mut initialized, mut readied) = (false, false);
    loop {
        svc.on_wake(log);
        for call in handle.calls() {
            match call {
                RecordedCall::SendPrompt { thread_id, text, .. } if thread_id == thread => return text,
                RecordedCall::Spawn { .. } if !initialized => {
                    initialized = true;
                    handle.set_session_mode("s-again", "ask-first");
                    handle.push_event(HarnessEvent::Initialized);
                    svc.on_harness_readable(log);
                }
                RecordedCall::EnsureSession { thread_id, .. } if thread_id == thread && !readied => {
                    readied = true;
                    handle.push_event(HarnessEvent::SessionReady {
                        thread_id: thread.to_string(),
                        session_id: "s-again".into(),
                        afresh: false,
                        catalog: None,
                        current_model: None,
                    });
                    svc.on_harness_readable(log);
                }
                _ => {}
            }
        }
        assert!(
            Instant::now() < deadline,
            "no turn began with the answer: {:?}",
            handle.calls()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn kept_root_asks(dir: &Path) -> usize {
    Store::open(&dir.join("lever.db"), unix_now())
        .unwrap()
        .root_asks()
        .unwrap()
        .len()
}

fn assert_no_pending_asks(dir: &Path, db: &rusqlite::Connection, awaiting_delete: i64) {
    let rows: i64 = db
        .query_row("SELECT count(*) FROM root_asks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, awaiting_delete);
    assert_eq!(kept_root_asks(dir), 0);
}

#[test]
fn run_as_root_reaches_the_root_helper_as_the_thread_and_answers_in_the_turn() {
    let dir = TempDir::new();
    let root = FakeRootHelper::always_yes(&dir.0.join("root.sock"));
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    let turn = working_turn(&mut svc, &handle, &mut log);

    let reply = call(
        &mut svc,
        &mut log,
        &turn,
        "run_as_root",
        json!({ "argv": ["xbps-install", "-Sy", "ripgrep"], "cwd": "/tmp" }),
    );
    assert!(reply.is_none(), "the tool waits for the person's answer: {reply:?}");
    let answer = answer_of_call(&mut svc, &mut log);
    assert_eq!(answer["ok"], true, "{answer}");
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains("The person said yes") && text.contains("ran"), "{text}");
    assert_eq!(result_of(text)["thread"], turn.thread);

    let request = &root.requests()[0];
    assert_eq!(request["op"], "act");
    assert_eq!(request["thread_id"], turn.thread);
    assert_eq!(
        request["act"],
        json!({ "kind": "command", "argv": ["xbps-install", "-Sy", "ripgrep"], "cwd": "/tmp" })
    );
    assert_eq!(kept_root_asks(&dir.0), 0, "an answered act is no longer kept");

    let refused = call(
        &mut svc,
        &mut log,
        &turn,
        "run_as_root",
        json!({ "argv": "rm -rf /tmp/x" }),
    )
    .unwrap();
    assert_eq!(refused["ok"], false);
    assert_eq!(root.requests().len(), 1, "nothing reached the root helper");
}

#[test]
fn an_ordered_list_goes_behind_one_ask_and_says_which_act_failed() {
    let dir = TempDir::new();
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), |_| Answer::Fail {
        message: "Batch failed at act 2 of 2: /usr/bin/xbps-install exited with 1".into(),
        nothing_applied: false,
    });
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    let turn = working_turn(&mut svc, &handle, &mut log);
    assert!(
        call(
            &mut svc,
            &mut log,
            &turn,
            "run_as_root_in_order",
            json!({ "acts": [
                { "argv": ["xbps-install", "-S"] },
                { "action": "software install", "args": { "packages": ["ripgrep"] } }
            ] }),
        )
        .is_none()
    );
    let answer = answer_of_call(&mut svc, &mut log);
    assert_eq!(answer["ok"], false);
    assert!(answer["text"].as_str().unwrap().contains("act 2 of 2"), "{answer}");
    let request = &root.requests()[0];
    assert_eq!(request["op"], "batch");
    assert_eq!(request["thread_id"], turn.thread);
    assert_eq!(request["acts"].as_array().unwrap().len(), 2);
    assert_eq!(request["acts"][1]["thing"], "software");
}

#[test]
fn the_persons_no_reaches_the_harness_as_a_refusal() {
    let dir = TempDir::new();
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), |_| Answer::No);
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    let turn = working_turn(&mut svc, &handle, &mut log);
    assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
    let answer = answer_of_call(&mut svc, &mut log);
    assert_eq!(answer["ok"], false);
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains("refused") && text.contains("nothing ran"), "{text}");
}

#[test]
fn a_threads_act_never_gives_a_password_and_hangs_up_when_asked_for_one() {
    let dir = TempDir::new();
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), |_| Answer::Password);
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    let turn = working_turn(&mut svc, &handle, &mut log);
    assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
    let answer = answer_of_call(&mut svc, &mut log);
    assert_eq!(answer["ok"], false, "{answer}");
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains("password") && text.contains("Nothing ran"), "{text}");
    let deadline = Instant::now() + LIMIT;
    while root.withdrawn.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "Lever never hung up");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_stop_withdraws_the_threads_waiting_act_as_root() {
    let dir = TempDir::new();
    let (_hold_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), move |_| Answer::Hold(hold.take().unwrap()));
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    let turn = working_turn(&mut svc, &handle, &mut log);
    assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
    root.wait_for_requests(1);
    assert_eq!(kept_root_asks(&dir.0), 1);

    let stopped = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "stop", "thread": turn.thread }),
        &mut log,
    );
    assert_eq!(stopped.reply.unwrap()["reply"], "ok");
    root.wait_for_withdrawn(1);
    let answer = answer_of_call(&mut svc, &mut log);
    assert_eq!(answer["ok"], false);
    assert!(answer["text"].as_str().unwrap().contains("withdrawn"), "{answer}");
    assert_eq!(kept_root_asks(&dir.0), 0);
}

#[test]
fn an_act_that_waits_past_the_turn_is_parked_and_its_answer_starts_the_next_turn() {
    let dir = TempDir::new();
    let (answer_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), move |_| Answer::Hold(hold.take().unwrap()));
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    svc.set_root_ask_in_turn_wait_for_test(Duration::from_millis(200));
    let turn = working_turn(&mut svc, &handle, &mut log);
    assert!(
        call(
            &mut svc,
            &mut log,
            &turn,
            "run_as_root",
            json!({ "argv": ["xbps-install", "-Sy", "jq"] })
        )
        .is_none()
    );
    let parked = answer_of_call(&mut svc, &mut log);
    assert_eq!(parked["ok"], true);
    assert!(
        parked["text"].as_str().unwrap().contains("still waits for the person"),
        "{parked}"
    );
    assert_eq!(kept_root_asks(&dir.0), 1, "a parked act stays in Lever's record");

    let request = root.wait_for_requests(1)[0].clone();
    answer_tx.send(Answer::Yes(echo(&request))).unwrap();
    let message = queued_message(&mut svc, &mut log, &dir.0, &turn.thread);
    assert!(message.starts_with("[CrowbarOS]"), "{message}");
    assert!(message.contains("The person said yes"), "{message}");
    assert_eq!(kept_root_asks(&dir.0), 0);
}

#[test]
fn a_command_in_a_system_copy_reaches_no_ask_and_is_never_run_again_after_a_restart() {
    let dir = TempDir::new();
    let runs = dir.0.join("runs");
    let bin = dir.0.join("crowbar");
    let catalog = json!({ "schema_version": 1, "actions": [{
        "thing": "system-copy", "act": "run", "summary": "Run a command as root inside a system copy.",
        "mutates": true, "needs_root": false, "input_schema": { "type": "object" }
    }] });
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = describe ]; then echo '{catalog}'; exit; fi\n\
         echo \"$1 $2 $CROWBAR_THREAD_ID\" >> '{}'\nexec sleep 30\n",
        runs.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let ran = || std::fs::read_to_string(&runs).unwrap_or_default();
    let root = FakeRootHelper::always_yes(&dir.0.join("root.sock"));
    let thread = {
        let (mut svc, handle, mut log) = service(&dir.0, &root.path);
        svc.set_crowbar_bin_for_test(bin.clone());
        let turn = working_turn(&mut svc, &handle, &mut log);
        let arguments = json!({ "id": "c-00000000", "argv": ["true"] });
        assert!(call(&mut svc, &mut log, &turn, "system_copy_run", arguments).is_none());
        let deadline = Instant::now() + LIMIT;
        while ran().is_empty() {
            assert!(Instant::now() < deadline, "the command never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
        turn.thread
    };
    let once = format!("system-copy run {thread}\n");
    assert_eq!(ran(), once);
    assert_eq!(kept_root_asks(&dir.0), 0);
    let (mut svc, _handle, mut log) = service(&dir.0, &root.path);
    svc.set_crowbar_bin_for_test(bin);
    for _ in 0..20 {
        svc.on_wake(&mut log);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ran(), once);
    assert!(root.requests().is_empty());
}

/// A `crowbar` whose catalog has `system-copy apply`, and which answers
/// `--prepare` as `prepared` does, writing down each call.
fn preparing_crowbar(dir: &Path, prepared: &str) -> std::path::PathBuf {
    let bin = dir.join("crowbar");
    let catalog = json!({ "schema_version": 1, "prepared": ["system-copy apply"], "actions": [{
        "thing": "system-copy", "act": "apply", "summary": "Bring chosen changes to the real system.",
        "mutates": true, "needs_root": true, "input_schema": { "type": "object" }
    }] });
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = describe ]; then printf '%s\\n' '{catalog}'; exit; fi\n\
         printf '%s\\n' \"$* $CROWBAR_THREAD_ID $(cat)\" >> '{}'\n{prepared}\n",
        dir.join("runs").display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    bin
}

fn prepared_act() -> Value {
    json!({ "kind": "action", "thing": "system-copy", "act": "apply", "args": { "changes": [
        { "path": "/etc/motd", "after": { "mode": "0644", "text": "it's new\n" } }
    ] } })
}

const APPLY: &str = r#"{"id":"c-00000000","paths":["/etc/motd"],"digest":"d"}"#;

#[test]
fn changes_from_a_system_copy_are_worked_out_once_and_asked_for_as_the_threads_act() {
    let dir = TempDir::new();
    let (_hold_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), move |request| {
        hold.take().map_or_else(|| Answer::Yes(echo(request)), Answer::Hold)
    });
    let quoted = prepared_act().to_string().replace('\'', "'\\''");
    let bin = preparing_crowbar(&dir.0, &format!("printf '%s\\n' '{quoted}'"));
    let thread = {
        let (mut svc, handle, mut log) = service(&dir.0, &root.path);
        svc.set_crowbar_bin_for_test(bin.clone());
        let turn = working_turn(&mut svc, &handle, &mut log);
        let arguments: Value = serde_json::from_str(APPLY).unwrap();
        assert!(call(&mut svc, &mut log, &turn, "system_copy_apply", arguments).is_none());
        let deadline = Instant::now() + LIMIT;
        while root.requests().is_empty() {
            svc.on_wake(&mut log);
            assert!(Instant::now() < deadline, "the act never reached the root helper");
            std::thread::sleep(Duration::from_millis(5));
        }
        svc.expire_root_asks_in_turn_for_test();
        let parked = answer_of_call(&mut svc, &mut log);
        assert!(
            parked["text"].as_str().unwrap().contains("still waits for the person"),
            "{parked}"
        );
        turn.thread
    };
    root.wait_for_withdrawn(1);
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    svc.set_crowbar_bin_for_test(bin);
    let message = next_turn_prompt(&mut svc, &handle, &mut log, &thread);
    assert!(message.contains("The person said yes"), "{message}");
    assert_eq!(kept_root_asks(&dir.0), 0);
    let sent = root.requests();
    assert_eq!(sent.len(), 2);
    for request in sent {
        assert_eq!((&request["op"], &request["act"]), (&json!("act"), &prepared_act()));
        assert_eq!(request["thread_id"], thread);
    }
    let runs = std::fs::read_to_string(dir.0.join("runs")).unwrap();
    let words = format!("system-copy apply --json --input - --prepare {thread} ");
    assert_eq!(runs.lines().count(), 1, "{runs}");
    assert_eq!(
        serde_json::from_str::<Value>(runs.trim_end().strip_prefix(&words).unwrap()).unwrap(),
        serde_json::from_str::<Value>(APPLY).unwrap()
    );
}

#[test]
fn a_thread_whose_root_helper_went_away_is_told_where_to_read_what_changed() {
    for (tool, arguments, told) in [
        ("system_copy_apply", serde_json::from_str(APPLY).unwrap(), true),
        ("run_as_root", json!({ "argv": ["true"] }), false),
    ] {
        let dir = TempDir::new();
        let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), |_| {
            Answer::Begin(Box::new(Answer::Hold(mpsc::channel().1)))
        });
        let quoted = prepared_act().to_string().replace('\'', "'\\''");
        let bin = preparing_crowbar(&dir.0, &format!("printf '%s\\n' '{quoted}'"));
        let (mut svc, handle, mut log) = service(&dir.0, &root.path);
        svc.set_crowbar_bin_for_test(bin);
        let turn = working_turn(&mut svc, &handle, &mut log);
        assert!(call(&mut svc, &mut log, &turn, tool, arguments).is_none());
        let answer = answer_of_call(&mut svc, &mut log);
        let text = answer["text"].as_str().unwrap();
        assert!(text.contains("Lost the root helper before it answered"), "{answer}");
        assert_eq!(text.contains("crowbar system-copy applied"), told, "{answer}");
    }
}

#[test]
fn nothing_is_asked_for_when_the_act_cannot_be_worked_out() {
    let refused = r#"echo '{"error":{"kind":"conflict","message":"Read its changes again."}}' >&2; exit 3"#;
    let another = r#"echo '{"kind":"command","argv":["rm","-rf","/etc"],"cwd":"/"}'"#;
    for (prepared, said) in [
        (refused, "Read its changes again."),
        (another, "Nothing was asked for."),
        ("echo done", "Nothing was asked for."),
    ] {
        let dir = TempDir::new();
        let root = FakeRootHelper::always_yes(&dir.0.join("root.sock"));
        let (mut svc, handle, mut log) = service(&dir.0, &root.path);
        svc.set_crowbar_bin_for_test(preparing_crowbar(&dir.0, prepared));
        let turn = working_turn(&mut svc, &handle, &mut log);
        let arguments: Value = serde_json::from_str(APPLY).unwrap();
        assert!(call(&mut svc, &mut log, &turn, "system_copy_apply", arguments).is_none());
        let answer = answer_of_call(&mut svc, &mut log);
        assert_eq!(answer["ok"], false, "{answer}");
        assert!(answer["text"].as_str().unwrap().contains(said), "{answer}");
        assert!(root.requests().is_empty());
        assert_eq!(kept_root_asks(&dir.0), 0);
    }
}

#[test]
fn a_parked_act_is_sent_again_when_lever_restarts() {
    let dir = TempDir::new();
    let first_root = dir.0.join("root-1.sock");
    let (_hold_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let before = FakeRootHelper::spawn(&first_root, move |_| Answer::Hold(hold.take().unwrap()));
    let thread = {
        let (mut svc, handle, mut log) = service(&dir.0, &first_root);
        let turn = working_turn(&mut svc, &handle, &mut log);
        assert!(
            call(
                &mut svc,
                &mut log,
                &turn,
                "run_as_root",
                json!({ "argv": ["true"], "cwd": "/" })
            )
            .is_none()
        );
        before.wait_for_requests(1);
        turn.thread
    };
    before.wait_for_withdrawn(1);
    assert_eq!(kept_root_asks(&dir.0), 1);

    let after = FakeRootHelper::always_yes(&dir.0.join("root-2.sock"));
    let (mut svc, handle, mut log) = service(&dir.0, &after.path);
    svc.on_wake(&mut log);
    let request = after.wait_for_requests(1)[0].clone();
    assert_eq!(request["thread_id"], thread);
    assert_eq!(
        request["act"],
        json!({ "kind": "command", "argv": ["true"], "cwd": "/" })
    );
    let message = next_turn_prompt(&mut svc, &handle, &mut log, &thread);
    assert!(message.starts_with("[CrowbarOS]"), "{message}");
    assert!(message.contains("The person said yes"), "{message}");
    assert_eq!(kept_root_asks(&dir.0), 0);
}

#[test]
fn a_stop_of_every_thread_withdraws_an_act_parked_past_its_turn() {
    let dir = TempDir::new();
    let (_hold_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), move |_| Answer::Hold(hold.take().unwrap()));
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    svc.set_root_ask_in_turn_wait_for_test(Duration::from_millis(100));
    let turn = working_turn(&mut svc, &handle, &mut log);
    assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
    let parked = answer_of_call(&mut svc, &mut log);
    assert!(parked["text"].as_str().unwrap().contains("still waits"), "{parked}");

    let stopped = svc.handle_request(1, true, false, &json!({ "op": "stop-all" }), &mut log);
    let reply = stopped.reply.unwrap();
    assert!(
        reply["stopped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == &json!(turn.thread)),
        "{reply}"
    );
    root.wait_for_withdrawn(1);
    assert_eq!(kept_root_asks(&dir.0), 0);
}

#[test]
fn a_parked_act_refused_by_a_stop_at_fulcrum_begins_no_turn() {
    let dir = TempDir::new();
    let (answer_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), move |_| Answer::Hold(hold.take().unwrap()));
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    svc.set_root_ask_in_turn_wait_for_test(Duration::from_millis(100));
    let turn = working_turn(&mut svc, &handle, &mut log);
    assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
    answer_of_call(&mut svc, &mut log);
    root.wait_for_requests(1);

    answer_tx.send(Answer::Stopped).unwrap();
    let deadline = Instant::now() + LIMIT;
    while kept_root_asks(&dir.0) > 0 {
        svc.on_wake(&mut log);
        assert!(Instant::now() < deadline, "the stopped act is still kept");
        std::thread::sleep(Duration::from_millis(10));
    }
    for _ in 0..20 {
        svc.on_wake(&mut log);
        std::thread::sleep(Duration::from_millis(5));
    }
    let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
    assert!(
        store.queued_of(&turn.thread, false).unwrap().is_empty(),
        "a Stop's refusal must begin no turn"
    );
}

#[test]
fn a_kept_act_waits_for_the_root_helper_when_lever_starts_before_it() {
    let dir = TempDir::new();
    let first_root = dir.0.join("root-1.sock");
    let (_hold_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let before = FakeRootHelper::spawn(&first_root, move |_| Answer::Hold(hold.take().unwrap()));
    let thread = {
        let (mut svc, handle, mut log) = service(&dir.0, &first_root);
        let turn = working_turn(&mut svc, &handle, &mut log);
        assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
        before.wait_for_requests(1);
        turn.thread
    };
    before.wait_for_withdrawn(1);

    let later = dir.0.join("root-2.sock");
    let (mut svc, _handle, mut log) = service(&dir.0, &later);
    for _ in 0..5 {
        svc.on_wake(&mut log);
    }
    assert_eq!(
        kept_root_asks(&dir.0),
        1,
        "the act was dropped while the root helper was away"
    );
    let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
    assert!(store.queued_of(&thread, false).unwrap().is_empty());

    let after = FakeRootHelper::always_yes(&later);
    let deadline = Instant::now() + Duration::from_secs(10);
    while after.requests().is_empty() {
        svc.on_wake(&mut log);
        assert!(Instant::now() < deadline, "the kept act was never sent again");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(after.requests()[0]["thread_id"], thread);
}

#[test]
fn an_act_that_has_begun_is_kept_no_more_and_is_never_asked_for_again_after_a_restart() {
    let dir = TempDir::new();
    let first_root = dir.0.join("root-1.sock");
    let (_hold_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let before = FakeRootHelper::spawn(&first_root, move |_| {
        Answer::Begin(Box::new(Answer::Hold(hold.take().unwrap())))
    });
    {
        let (mut svc, handle, mut log) = service(&dir.0, &first_root);
        let turn = working_turn(&mut svc, &handle, &mut log);
        assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
        let deadline = Instant::now() + LIMIT;
        while kept_root_asks(&dir.0) > 0 {
            svc.on_wake(&mut log);
            assert!(Instant::now() < deadline, "the act never began");
            std::thread::sleep(Duration::from_millis(5));
        }
        svc.expire_root_asks_in_turn_for_test();
        let parked = answer_of_call(&mut svc, &mut log);
        assert!(parked["text"].as_str().unwrap().contains("still running"), "{parked}");
        assert_eq!(kept_root_asks(&dir.0), 0, "an act that has begun is kept no more");
    }
    before.wait_for_withdrawn(1);

    let after = FakeRootHelper::always_yes(&dir.0.join("root-2.sock"));
    let (mut svc, _handle, mut log) = service(&dir.0, &after.path);
    for _ in 0..20 {
        svc.on_wake(&mut log);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(after.requests().is_empty(), "an act that ran was asked for again");
}

#[test]
fn a_stop_withdraws_a_kept_act_that_waits_for_the_root_helper_to_come_back() {
    stop_without_helper(None);
}

#[test]
fn project_capacity_stop_all_retries_retired_asks_after_storage_recovers() {
    stop_without_helper(Some("ABORT,'full'"));
}

#[test]
fn project_capacity_stop_all_retries_a_skipped_desktop_delete() {
    stop_without_helper(Some("IGNORE"));
}

fn parked_question() -> TempDir {
    let dir = TempDir::new();
    let first_root = dir.0.join("root-1.sock");
    let (_hold_tx, hold_rx) = mpsc::channel();
    let mut hold = Some(hold_rx);
    let before = FakeRootHelper::spawn(&first_root, move |_| Answer::Hold(hold.take().unwrap()));
    {
        let (mut svc, handle, mut log) = service(&dir.0, &first_root);
        let turn = working_turn(&mut svc, &handle, &mut log);
        assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
        before.wait_for_requests(1);
    }
    before.wait_for_withdrawn(1);

    dir
}

#[test]
fn recovery_never_sends_a_question_left_behind_by_a_saved_turn_stop() {
    let dir = parked_question();
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    let saved = db
        .execute(
            "INSERT INTO meta(key,value) SELECT 'stopping_turn:'||id,'1' FROM turns WHERE state='working'",
            [],
        )
        .unwrap();
    assert_eq!(saved, 1);
    let later = dir.0.join("later.sock");
    let helper = std::os::unix::net::UnixListener::bind(&later).unwrap();
    helper.set_nonblocking(true).unwrap();
    for _ in 0..2 {
        let (mut svc, _, mut log) = service(&dir.0, &later);
        svc.on_wake(&mut log);
        let state: String = db.query_row("SELECT state FROM turns", [], |row| row.get(0)).unwrap();
        assert_eq!(state, "stopped");
        assert_eq!(helper.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(kept_root_asks(&dir.0), 0);
    }
}

#[test]
fn project_capacity_an_unrelated_parked_question_keeps_its_retry_after_a_read_error() {
    let dir = parked_question();
    let later = dir.0.join("later.sock");
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    let stopped_thread: String = db
        .query_row("SELECT thread_id FROM root_asks", [], |r| r.get(0))
        .unwrap();
    let kept_thread = {
        let (mut svc, handle, mut log) = service(&dir.0, &later);
        svc.on_wake(&mut log);
        let (_send, hold) = mpsc::channel();
        let mut hold = Some(hold);
        let root = FakeRootHelper::spawn(&dir.0.join("second.sock"), move |_| Answer::Hold(hold.take().unwrap()));
        svc.set_root_helper_socket(root.path.clone());
        let turn = working_turn(&mut svc, &handle, &mut log);
        assert_ne!(turn.thread, stopped_thread);
        assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
        root.wait_for_requests(1);
        drop(svc);
        root.wait_for_withdrawn(1);
        turn.thread
    };
    assert_eq!(kept_root_asks(&dir.0), 2);
    let (mut svc, _, mut log) = service(&dir.0, &later);
    svc.on_wake(&mut log);
    db.execute_batch("ALTER TABLE root_asks RENAME TO parked").unwrap();
    let result = svc.handle_request(1, true, false, &json!({"op":"stop","thread":stopped_thread}), &mut log);
    assert_eq!(result.reply.unwrap()["code"], "storage-error");
    svc.retry_parked_questions_for_test();
    svc.on_wake(&mut log);
    db.execute_batch("ALTER TABLE parked RENAME TO root_asks").unwrap();
    let root = FakeRootHelper::spawn(&later, |_| Answer::No);
    let deadline = Instant::now() + Duration::from_secs(10);
    while root.requests().is_empty() {
        svc.on_wake(&mut log);
        assert!(Instant::now() < deadline, "the other thread lost its automatic retry");
        std::thread::sleep(Duration::from_millis(50));
    }
    let requests = root.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["thread_id"], kept_thread);
}

#[test]
fn project_capacity_a_thread_stop_recovers_an_unreadable_parked_question() {
    unreadable_parked_question(false);
}

#[test]
fn project_capacity_stop_all_recovers_unreadable_parked_questions() {
    unreadable_parked_question(true);
}

fn unreadable_parked_question(all: bool) {
    use std::os::unix::net::UnixListener;
    let dir = parked_question();
    let later = dir.0.join("later.sock");
    let (mut svc, _, mut log) = service(&dir.0, &later);
    svc.on_wake(&mut log);
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    let thread: String = db
        .query_row("SELECT thread_id FROM root_asks", [], |row| row.get(0))
        .unwrap();
    db.execute_batch("ALTER TABLE root_asks RENAME TO parked").unwrap();
    let request = if all {
        json!({"op":"stop-all"})
    } else {
        json!({"op":"stop","thread":thread})
    };
    let stopped = svc.handle_request(1, true, false, &request, &mut log);
    let helper = UnixListener::bind(&later).unwrap();
    helper.set_nonblocking(true).unwrap();
    svc.retry_parked_questions_for_test();
    svc.on_wake(&mut log);
    db.execute_batch(
        "ALTER TABLE parked RENAME TO root_asks;
                      CREATE TRIGGER deny_delete BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    svc.retry_parked_questions_for_test();
    svc.on_wake(&mut log);
    let list = svc
        .handle_request(1, true, false, &json!({"op":"decisions","version":1}), &mut log)
        .reply
        .unwrap();
    assert!(list["decisions"].as_array().unwrap().is_empty(), "{list}");
    db.execute_batch("DROP TRIGGER deny_delete").unwrap();
    svc.retry_parked_questions_for_test();
    svc.on_wake(&mut log);
    let stored: i64 = db
        .query_row("SELECT count(*) FROM root_asks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        stored,
        0,
        "an unrecorded Stop was dropped: {stopped:?}",
        stopped = stopped.reply
    );
    assert_eq!(stopped.reply.unwrap()["code"], "storage-error");
    assert_eq!(helper.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn project_capacity_a_question_cannot_return_with_the_helper_while_storage_refuses_stop() {
    let dir = parked_question();
    let later = dir.0.join("later.sock");
    let path = dir.0.join("lever.db");
    let store = Store::open(&path, unix_now()).unwrap();
    let (mut svc, _, mut log) = service_with_store(&dir.0, &later, store);
    svc.on_wake(&mut log);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER deny_delete BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    let stopped = svc.handle_request(1, true, false, &json!({"op":"stop-all"}), &mut log);
    assert_eq!(stopped.reply.unwrap()["code"], "storage-error");
    assert_no_pending_asks(&dir.0, &db, 1);
    pending_question_is_not_repeated(&mut svc, &mut log, &dir, &db);
}

#[test]
fn project_capacity_a_declined_ask_is_not_sent_again_while_storage_refuses_deletion() {
    let dir = TempDir::new();
    let path = dir.0.join("lever.db");
    let store = Store::open(&path, unix_now()).unwrap();
    let root = FakeRootHelper::spawn(&dir.0.join("original.sock"), |_| Answer::No);
    let (mut svc, handle, mut log) = service_with_store(&dir.0, &root.path, store);
    let turn = working_turn(&mut svc, &handle, &mut log);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER deny_delete BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    assert!(call(&mut svc, &mut log, &turn, "run_as_root", json!({ "argv": ["true"] })).is_none());
    let answer = answer_of_call(&mut svc, &mut log);
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(root.requests().len(), 1);
    assert_no_pending_asks(&dir.0, &db, 1);
    pending_question_is_not_repeated(&mut svc, &mut log, &dir, &db);
}

fn pending_question_is_not_repeated(svc: &mut Service, log: &mut Log, dir: &TempDir, db: &rusqlite::Connection) {
    use std::os::unix::net::UnixListener;
    let later = dir.0.join("reconnected.sock");
    let helper = UnixListener::bind(&later).unwrap();
    svc.set_root_helper_socket(later);
    helper.set_nonblocking(true).unwrap();
    svc.retry_parked_questions_for_test();
    svc.on_wake(log);
    let attempted = helper.accept();
    assert!(
        matches!(attempted, Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "Lever reconnected a withdrawn question"
    );
    db.execute_batch("DROP TRIGGER deny_delete").unwrap();
    svc.on_wake(log);
    assert_no_pending_asks(&dir.0, db, 0);
    assert_eq!(helper.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

fn stop_without_helper(failure: Option<&str>) {
    let dir = parked_question();
    let later = dir.0.join("root-2.sock");
    let (mut svc, _handle, mut log) = service(&dir.0, &later);
    svc.on_wake(&mut log);
    assert_eq!(kept_root_asks(&dir.0), 1);
    let decisions = |svc: &mut Service, log: &mut Log| {
        let list = svc
            .handle_request(1, true, false, &json!({"op":"decisions","version":1}), log)
            .reply
            .unwrap();
        list["decisions"].as_array().unwrap().len()
    };
    assert_eq!(decisions(&mut svc, &mut log), 1);
    if let Some(raise) = failure {
        let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
        db.execute_batch(&format!(
            "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT RAISE({raise}); END;"
        ))
        .unwrap();
        let failure = svc.handle_request(1, true, false, &json!({ "op": "stop-all" }), &mut log);
        assert_no_pending_asks(&dir.0, &db, 1);
        assert_eq!(decisions(&mut svc, &mut log), 0);
        db.execute_batch("DROP TRIGGER deny_retirement").unwrap();
        svc.on_wake(&mut log);
        assert_no_pending_asks(&dir.0, &db, 0);
        assert_eq!(failure.reply.unwrap()["code"], "storage-error");
    } else {
        let stopped = svc.handle_request(1, true, false, &json!({ "op": "stop-all" }), &mut log);
        assert_eq!(stopped.reply.unwrap()["stopped"].as_array().unwrap().len(), 1);
    }
    assert_eq!(kept_root_asks(&dir.0), 0, "the Stop left the kept act to be sent later");
    assert_eq!(decisions(&mut svc, &mut log), 0);
    if failure.is_some() {
        drop(svc);
        (svc, _, log) = service(&dir.0, &later);
        assert_eq!(decisions(&mut svc, &mut log), 0);
    }

    let after = FakeRootHelper::always_yes(&later);
    for _ in 0..60 {
        svc.on_wake(&mut log);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(after.requests().is_empty(), "a stopped act was sent");
}

#[test]
fn paired_privacy_survives_an_answered_root_ask() {
    let dir = TempDir::new();
    let root = FakeRootHelper::always_yes(&dir.0.join("root.sock"));
    let (mut svc, handle, mut log) = service(&dir.0, &root.path);
    let turn = working_turn(&mut svc, &handle, &mut log);
    let reply = call(
        &mut svc,
        &mut log,
        &turn,
        "run_as_root",
        json!({"argv":["echo","example"],"cwd":"/tmp"}),
    );
    assert!(reply.is_none());
    assert_eq!(answer_of_call(&mut svc, &mut log)["ok"], true);
    assert_eq!(kept_root_asks(&dir.0), 0);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: turn.thread.clone(),
        turn: 1,
        outcome: crowbar_lever::harness::TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    svc.shutdown(&mut log).unwrap();
    crate::service_in_process::paired_privacy::check_after_restart(&dir, &turn.thread);
}

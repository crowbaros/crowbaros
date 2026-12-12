use crate::common::{RunningLever, TempDir, handshake, my_uid, read_until, resume, text_of, turn_events, write_frame};
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::path::Path;

fn start(dir: &Path) -> RunningLever {
    start_with_instances(dir, Vec::new())
}

fn start_with_instances(dir: &Path, mut instances: Vec<Value>) -> RunningLever {
    let file = dir.join("settings.json");
    let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite/codex_stub.py");
    instances.push(json!({"id":"fixture","kind":"codex","name":"Fixture","enabled":true,
        "program":"/usr/bin/python3","args":[stub],"config_dir":dir}));
    let settings = json!({"version":1,"instances":instances,"new_thread":{}});
    std::fs::write(&file, settings.to_string()).unwrap();
    RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &["--settings".into(), file.display().to_string()],
        &[],
    )
}

fn call(peer: &mut UnixStream, request: Value) -> Value {
    write_frame(peer, &request).unwrap();
    read_until(peer, |v| v.get("reply").is_some())
}

fn send(peer: &mut UnixStream, thread: Option<&str>, text: &str) -> (String, u64) {
    let sent = call(
        peer,
        json!({"op":"send","thread":thread,"cwd":"/tmp","instance":"fixture","text":text}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    (sent["thread"].as_str().unwrap().into(), sent["turn"].as_u64().unwrap())
}

#[test]
fn native_turns_stream_once_and_approvals_expire() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let models = call(&mut peer, json!({"op":"models","instance":"fixture"}));
    assert_eq!(models["models"][0]["id"], "fixture", "{models}");
    let (tid, turn) = send(&mut peer, None, "hello");
    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    for (choice, expected) in [("once", "accept"), ("no", "decline")] {
        let (_, turn) = send(&mut peer, Some(&tid), "run");
        let req = read_until(&mut peer, |v| v["event"] == "request" || v["event"] == "failed");
        assert_eq!(req["state"], "waiting", "{req}");
        let answer = json!({"op":"answer","thread":tid,"request":req["request"],"answer":choice});
        assert_eq!(call(&mut peer, answer.clone())["reply"], "ok");
        let events = turn_events(&mut peer, &tid, turn);
        assert_eq!(text_of(&events), expected, "{events:?}");
        assert_eq!(call(&mut peer, answer)["reply"], "error");
    }
    let (_, turn) = send(&mut peer, Some(&tid), "private");
    assert_eq!(text_of(&turn_events(&mut peer, &tid, turn)), "private");
    let record = resume(&mut peer, &tid).to_string();
    for key in ["never-persist", "native-", "CROWBAR_MCP", "turn/start"] {
        assert!(!record.contains(key));
    }
}

#[test]
fn stopping_one_thread_leaves_another_running() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut a = handshake(&lever.person);
    let mut b = handshake(&lever.person);
    let (one, _) = send(&mut a, None, "wait");
    let (two, _) = send(&mut b, None, "wait");
    for peer in [&mut a, &mut b] {
        let event = read_until(peer, |v| v["event"] == "text" || v["event"] == "failed");
        assert_eq!(event["text"], "waiting", "{event}");
    }
    call(&mut a, json!({"op":"stop","thread":one}));
    assert_eq!(read_until(&mut a, |v| v["event"] == "stopped")["thread"], one);
    let steered = call(&mut b, json!({"op":"send","thread":two,"text":"go"}));
    assert_eq!(steered["reply"], "steered", "{steered}");
    assert_eq!(read_until(&mut b, |v| v["event"] == "done")["thread"], two);
}

#[test]
fn resume_busy_and_missing_sessions_never_silently_fork() {
    let dir = TempDir::new();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (tid, n) = send(&mut peer, None, "hello");
    assert_eq!(text_of(&turn_events(&mut peer, &tid, n)), "answered");
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    std::fs::write(dir.0.join("busy"), "").unwrap();
    let (_, n) = send(&mut peer, Some(&tid), "next");
    let events = turn_events(&mut peer, &tid, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    std::fs::remove_file(dir.0.join("busy")).unwrap();
    std::fs::write(dir.0.join("missing"), "").unwrap();
    let _ = send(&mut peer, Some(&tid), "again");
    let req = read_until(&mut peer, |v| v["event"] == "request" || v["event"] == "failed");
    assert_eq!(req["state"], "waiting", "{req}");
    assert_eq!(
        call(
            &mut peer,
            json!({"op":"answer","thread":tid,"request":req["request"],"answer":"no"})
        )["reply"],
        "ok"
    );
    read_until(&mut peer, |v| v["event"] == "failed");
    std::fs::remove_file(dir.0.join("missing")).unwrap();
    let (_, n) = send(&mut peer, Some(&tid), "continue");
    let events = turn_events(&mut peer, &tid, n);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(resume(&mut peer, &tid)["turns"][0]["answer"], "answered");
}

#[test]
fn thread_controls_use_native_settings_and_compaction_keeps_the_record() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send(&mut peer, None, "/plan on");
    assert!(text_of(&turn_events(&mut peer, &tid, turn)).contains("Planning on"));
    for (message, answer) in [("/fast on", "Fast on"), ("Use $check", "checked")] {
        let (_, turn) = send(&mut peer, Some(&tid), message);
        assert_eq!(text_of(&turn_events(&mut peer, &tid, turn)), answer);
    }
    let list = call(&mut peer, json!({"op":"commands","thread":tid}));
    let commands = list["commands"].as_array().unwrap();
    for (kind, text) in [("skill", "check"), ("limits", "25% used"), ("context", "90 of 1000")] {
        assert!(
            commands
                .iter()
                .any(|cmd| cmd["kind"] == kind && cmd.to_string().contains(text)),
            "{list}"
        );
    }
    let (_, turn) = send(&mut peer, Some(&tid), "/compact");
    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert!(text_of(&events).is_empty());
    assert_eq!(resume(&mut peer, &tid)["turns"][2]["answer"], "checked");
}

#[test]
fn bridge_confirmation_is_required_on_both_start_and_resume() {
    let dir = TempDir::new();
    let mut tid = None;
    for (answer, expected) in [("once", "scheduled"), ("no", "declined")] {
        let mut lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let (thread, n) = send(&mut peer, tid.as_deref(), "set a wait");
        let req = read_until(&mut peer, |v| v["event"] == "request" || v["event"] == "failed");
        assert_eq!(req["title"], "set_wait", "{req}");
        assert_eq!(req["thread"], thread);
        let answer = json!({"op":"answer","thread":thread,"request":req["request"],"answer":answer});
        assert_eq!(call(&mut peer, answer.clone())["reply"], "ok");
        assert_eq!(text_of(&turn_events(&mut peer, &thread, n)), expected);
        assert_eq!(call(&mut peer, answer)["code"], "no-request");
        tid = Some(thread);
        lever.kill_and_wait();
    }
}

#[test]
fn malformed_frames_or_loss_of_a_sent_turn_never_resend() {
    for message in ["malformed", "broken", "restart the harness"] {
        let dir = TempDir::new();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let (tid, n) = send(&mut peer, None, message);
        let events = turn_events(&mut peer, &tid, n);
        assert_eq!(events.last().unwrap()["event"], "interrupted", "{events:?}");
        assert_eq!(resume(&mut peer, &tid)["turns"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn explicit_recovery_keeps_previous_answers_and_withdraws_pre_restart_requests() {
    let dir = TempDir::new();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (tid, n) = send(&mut peer, None, "hello");
    assert_eq!(text_of(&turn_events(&mut peer, &tid, n)), "answered");
    send(&mut peer, Some(&tid), "run");
    let old = read_until(&mut peer, |v| v["event"] == "request");
    lever.kill_and_wait();
    std::fs::write(dir.0.join("missing"), "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(
        call(
            &mut peer,
            json!({"op":"answer","thread":tid,"request":old["request"],"answer":"once"})
        )["code"],
        "no-request"
    );
    let (_, n) = send(&mut peer, Some(&tid), "with history");
    let req = read_until(&mut peer, |v| v["event"] == "request" || v["event"] == "failed");
    assert_eq!(req["state"], "waiting", "{req}");
    assert_eq!(
        call(
            &mut peer,
            json!({"op":"answer","thread":tid,"request":req["request"],"answer":"once"})
        )["reply"],
        "ok"
    );
    let events = turn_events(&mut peer, &tid, n);
    assert_eq!(text_of(&events), "recovered", "{events:?}");
}

#[test]
fn access_tightens_live_then_blocks_a_wider_resume_before_opening_the_session() {
    let dir = TempDir::new();
    let full = dir.0.join("full");
    let opened = dir.0.join("opened");
    let access = dir.0.join("access");
    std::fs::write(&full, "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let catalog = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    assert_eq!(catalog["modes"][0]["id"], "unrestricted", "{catalog}");
    let (tid, n) = send(&mut peer, None, "hello");
    assert_eq!(text_of(&turn_events(&mut peer, &tid, n)), "answered");
    assert_eq!(std::fs::read_to_string(&opened).unwrap(), "danger-full-access");
    assert_eq!(std::fs::read_to_string(&access).unwrap(), "dangerFullAccess/never");
    std::fs::remove_file(&full).unwrap();
    let (_, n) = send(&mut peer, Some(&tid), "again");
    assert_eq!(text_of(&turn_events(&mut peer, &tid, n)), "answered");
    assert_eq!(std::fs::read_to_string(&access).unwrap(), "readOnly/on-request");
    assert_eq!(resume(&mut peer, &tid)["mode"], "read-only");
    lever.kill_and_wait();
    std::fs::remove_file(&opened).unwrap();
    std::fs::write(&full, "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (_, n) = send(&mut peer, Some(&tid), "continue");
    let events = turn_events(&mut peer, &tid, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(
        events.last().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("Choose access")
    );
    assert!(!opened.exists());
    let choice = call(&mut peer, json!({"op":"set-mode","thread":tid,"mode":"read-only"}));
    assert_eq!(choice["reply"], "mode-set", "{choice}");
    let (_, n) = send(&mut peer, Some(&tid), "continue");
    let events = turn_events(&mut peer, &tid, n);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(std::fs::read_to_string(&opened).unwrap(), "read-only");
    assert_eq!(std::fs::read_to_string(&access).unwrap(), "readOnly/on-request");
}

#[test]
fn moves_between_different_access_policies_wait_for_a_persons_choice_in_both_directions() {
    let dir = TempDir::new();
    let script = dir.0.join("acp.json");
    std::fs::write(
        &script,
        json!({"modes":false,"models":[{"id":"other-model","name":"Other"}],
        "default_model":"other-model", "turns":[{"steps":[{"kind":"text","text":"other answer"}]}]})
        .to_string(),
    )
    .unwrap();
    let instance = json!({"id":"other","kind":"acp","name":"Other","enabled":true,
        "program":crate::common::stub_bin(),"args":["--script",script]});
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    let initial = call(
        &mut peer,
        json!({"op":"send","instance":"other","text":"hello","cwd":"/tmp"}),
    );
    assert_eq!(initial["reply"], "sent", "{initial}");
    let tid = initial["thread"].as_str().unwrap();
    let initial_events = turn_events(&mut peer, tid, 1);
    assert_eq!(text_of(&initial_events), "other answer", "{initial_events:?}");
    for (id, model, mode, answer) in [
        ("fixture", "fixture", "read-only", "answered"),
        ("other", "other-model", "ask-first", "other answer"),
    ] {
        let moved = call(
            &mut peer,
            json!({"op":"set-model","thread":tid,"instance":id,"model":model}),
        );
        assert_eq!(moved["reply"], "model-set", "{moved}");
        assert_eq!(resume(&mut peer, tid)["mode"], "choose-access");
        let blocked = call(&mut peer, json!({"op":"send","thread":tid,"text":"continue"}));
        assert_eq!(blocked["code"], "invalid-mode", "{blocked}");
        let choice = call(&mut peer, json!({"op":"set-mode","thread":tid,"mode":mode}));
        assert_eq!(choice["reply"], "mode-set", "{choice}");
        let sent = call(&mut peer, json!({"op":"send","thread":tid,"text":"continue"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(&mut peer, tid, sent["turn"].as_u64().unwrap());
        assert_eq!(text_of(&events), answer, "{events:?}");
        assert_eq!(resume(&mut peer, tid)["mode"], mode);
    }
}

#[test]
fn terminal_history_is_read_without_resuming_and_first_continuation_requires_a_choice() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("session_index.jsonl"), "{}\n").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.surface);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    let mut list = call(&mut peer, json!({"op":"list","watch":true}));
    if list["threads"].as_array().is_none_or(Vec::is_empty) {
        list = read_until(&mut peer, |v| {
            v["event"] == "threads" && v["threads"].as_array().is_some_and(|t| !t.is_empty())
        });
    }
    assert_eq!(list["threads"].as_array().unwrap().len(), 1, "{list}");
    let tid = list["threads"][0]["thread"].as_str().unwrap();
    let record = resume(&mut peer, tid);
    assert_eq!(record["mode"], "choose-access", "{record}");
    assert_eq!(record["turns"][0]["answer"], "first", "{record}");
    assert_eq!(record["turns"][1]["answer"], "second", "{record}");
    let blocked = call(&mut peer, json!({"op":"send","thread":tid,"text":"continue"}));
    assert_eq!(blocked["code"], "invalid-mode", "{blocked}");
    let opened = dir.0.join("opened");
    assert!(!opened.exists());
    let choice = call(&mut peer, json!({"op":"set-mode","thread":tid,"mode":"read-only"}));
    assert_eq!(choice["reply"], "mode-set", "{choice}");
    let (_, n) = send(&mut peer, Some(tid), "continue");
    let events = turn_events(&mut peer, tid, n);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(std::fs::read_to_string(&opened).unwrap(), "read-only");
}

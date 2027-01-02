//! End-to-end CI integration tests for Lever's Claude Code adapter
//! (`crowbar-lever` driving `crowbar-stub-claude`).

mod discovery;
mod follow_ups;
mod long_commands;
mod own_turns;
pub(crate) mod project_actions;
mod scheduled;
mod unanswered;
mod workflow;

use crate::common;

use common::fake_fulcrum::FakeFulcrum;
use common::{
    RunningLever, TempDir, handshake, live_log_entries, my_uid, read_frame, read_until, resume, steer, stub_claude_bin,
    text_of, turn_events, write_frame,
};
use crowbar_lever::settings::SETTINGS_VERSION;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

fn transcripts(config: &Path) -> Vec<std::path::PathBuf> {
    let projects = config.join("projects");
    if !projects.exists() {
        return Vec::new();
    }
    std::fs::read_dir(projects)
        .unwrap()
        .flat_map(|folder| std::fs::read_dir(folder.unwrap().path()).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect()
}

fn write_claude_settings(dir: &Path, instances: Value) -> std::path::PathBuf {
    let settings_path = dir.join("lever-settings.json");
    let body = json!({
        "version": SETTINGS_VERSION,
        "instances": instances,
        "new_thread": {},
    });
    std::fs::write(&settings_path, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
    settings_path
}

pub(super) fn claude_instance_json(
    id: &str,
    name: &str,
    script: &Path,
    log: Option<&Path>,
    config_dir: Option<&Path>,
) -> Value {
    let mut args = vec!["--script".to_string(), script.to_str().unwrap().to_string()];
    if let Some(log) = log {
        args.push("--log".to_string());
        args.push(log.to_str().unwrap().to_string());
    }
    let mut inst = json!({
        "id": id,
        "kind": "claude-code",
        "name": name,
        "accent": "#d97757",
        "enabled": true,
        "program": stub_claude_bin(),
        "args": args,
        "env": {},
    });
    if let Some(cfg) = config_dir {
        inst["config_dir"] = json!(cfg.to_str().unwrap());
    }
    inst
}

pub(super) fn write_stub_account(cfg_dir: &Path, email: &str) {
    std::fs::create_dir_all(cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("account.json"),
        serde_json::to_vec(&json!({
            "tokenSource": "oauth",
            "email": email,
            "apiProvider": "firstParty"
        }))
        .unwrap(),
    )
    .unwrap();
}

pub(super) fn wait_for_instance_state(person: &mut UnixStream, id: &str, expected: &str) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        write_frame(person, &json!({ "op": "instances" })).unwrap();
        let reply = read_until(person, |f| f.get("reply").is_some());
        if let Some(inst) = reply["instances"]
            .as_array()
            .and_then(|arr| arr.iter().find(|i| i["id"] == id))
            && inst["state"] == expected
        {
            return inst.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for instance {id} to reach {expected}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn send_to(
    person: &mut UnixStream,
    thread: Option<&str>,
    instance: Option<&str>,
    text: &str,
    cwd: &Path,
) -> (String, u64) {
    let mut req = json!({
        "op": "send",
        "thread": thread,
        "text": text,
        "cwd": cwd.to_str().unwrap(),
    });
    if let Some(inst) = instance {
        req["instance"] = json!(inst);
    }
    write_frame(person, &req).unwrap();
    let sent = read_until(person, |f| f.get("reply").is_some());
    assert_eq!(sent["reply"], "sent", "{sent}");
    (
        sent["thread"].as_str().unwrap().to_string(),
        sent["turn"].as_u64().unwrap(),
    )
}

fn assert_no_claude_internals(value: &Value, forbidden: &[&str]) {
    let text = value.to_string();
    for needle in forbidden {
        assert!(!text.contains(needle), "wire leaked {needle:?}: {text}");
    }
}

const NO_CLAUDE_SIGN_IN: &[(&str, &str)] = &[
    ("ANTHROPIC_API_KEY", ""),
    ("ANTHROPIC_AUTH_TOKEN", ""),
    ("CLAUDE_CODE_OAUTH_TOKEN", ""),
];

#[test]
fn a_first_account_check_that_times_out_leaves_sign_in_unknown_until_a_reply() {
    let dir = TempDir::new();
    let slow = dir.0.join("slow");
    let ready = dir.0.join("ready");
    write_stub_account(&slow, "slow@example.org");
    write_stub_account(&ready, "ready@example.org");
    let gate = slow.join("hold-account");
    std::fs::write(&gate, "").unwrap();
    let script = common::write_script(
        &dir.0,
        &json!({"rules":[{"contains":"hello","steps":[{"step":"text","text":"Hello!"}]}]}),
    );
    let settings = write_claude_settings(
        &dir.0,
        json!([
            claude_instance_json("slow", "Slow", &script, None, Some(&slow)),
            claude_instance_json("ready", "Ready", &script, None, Some(&ready))
        ]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        NO_CLAUDE_SIGN_IN,
    );
    let mut person = handshake(&lever.person);
    person.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let status = call(&mut person, json!({"op":"instances"}));
    let instances = &status["instances"];
    assert_eq!(instances[1]["state"], "signed-in", "{status}");
    assert_eq!(instances[0]["state"], "sign-in-unknown", "{status}");
    assert!(instances[0]["signed_in_as"].is_null());
    assert!(
        instances[0]["state_detail"]
            .as_str()
            .unwrap()
            .contains("Check harnesses")
    );
    let current = call(&mut person, json!({"op":"status"}));
    assert_eq!(current["harnesses"][0]["state"], "sign-in-unknown", "{current}");
    let invalid = call(
        &mut person,
        json!({"op":"send","instance":"slow","mode":"read-only","text":"hello","cwd":dir.0}),
    );
    assert_eq!(invalid["code"], "invalid-mode", "{invalid}");
    let blocked = call(
        &mut person,
        json!({"op":"send","instance":"slow","text":"hello","cwd":dir.0}),
    );
    assert_eq!(blocked["code"], "refused", "{blocked}");
    assert!(blocked["message"].as_str().unwrap().contains("Check harnesses"));
    let check_turn = |person: &mut UnixStream, instance| {
        let (thread, turn) = send_to(person, None, Some(instance), "hello", &dir.0);
        let events = turn_events(person, &thread, turn);
        assert_eq!(text_of(&events), "Hello!", "{events:?}");
        assert_eq!(events.last().unwrap()["event"], "done");
    };
    check_turn(&mut person, "ready");
    std::fs::remove_file(gate).unwrap();
    let refreshed = call(&mut person, json!({"op":"check-instances","id":"slow"}));
    assert_eq!(refreshed["instances"][0]["state"], "signed-in", "{refreshed}");
    assert!(refreshed["instances"][0]["state_detail"].is_null());
    check_turn(&mut person, "slow");
}

#[test]
fn a_claude_refresh_without_an_account_reply_keeps_a_known_identity_with_local_credentials() {
    let dir = TempDir::new();
    let (_lever, mut peer) = configured_parent_in(&dir.0, json!({}), &dir.0, &[], NO_CLAUDE_SIGN_IN);
    peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let account = dir.0.join("account");
    let first = call(&mut peer, json!({"op":"instances"}));
    assert_eq!(first["instances"][0]["signed_in_as"], "person@example.org");
    std::fs::write(account.join(".credentials.json"), r#"{"fixture":true}"#).unwrap();
    let gate = account.join("hold-account");
    std::fs::write(&gate, "").unwrap();
    let refresh = |peer: &mut UnixStream| call(peer, json!({"op":"check-instances"}))["instances"][0].clone();
    let missed = refresh(&mut peer);
    std::fs::remove_file(gate).unwrap();
    assert_eq!(missed["state"], "signed-in");
    assert_eq!(missed["signed_in_as"], "person@example.org");
    let reply = account.join("account.json");
    std::fs::write(&reply, r#"{"tokenSource":"oauth"}"#).unwrap();
    let anonymous = refresh(&mut peer);
    assert_eq!(anonymous["state"], "signed-in");
    assert!(anonymous["signed_in_as"].is_null());
    write_stub_account(&account, "new@example.org");
    assert_eq!(refresh(&mut peer)["signed_in_as"], "new@example.org");
    std::fs::write(reply, r#"{"tokenSource":"none"}"#).unwrap();
    let signed_out = refresh(&mut peer);
    assert_eq!(signed_out["state"], "not-signed-in");
    assert!(signed_out["signed_in_as"].is_null());
}

#[test]
fn a_claude_refresh_without_an_account_reply_cannot_name_an_anonymous_account_from_a_local_file() {
    let dir = TempDir::new();
    let env = [
        ("ANTHROPIC_API_KEY", "example"),
        ("ANTHROPIC_AUTH_TOKEN", ""),
        ("CLAUDE_CODE_OAUTH_TOKEN", ""),
    ];
    let (_lever, mut peer) = configured_parent_in(&dir.0, json!({}), &dir.0, &[], &env);
    peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let account = dir.0.join("account");
    std::fs::write(
        account.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"old@example.org"}}"#,
    )
    .unwrap();
    std::fs::write(account.join("account.json"), r#"{"apiKeySource":"environment"}"#).unwrap();
    let refresh = |peer: &mut UnixStream| call(peer, json!({"op":"check-instances"}))["instances"][0].clone();
    let anonymous = refresh(&mut peer);
    assert_eq!(anonymous["state"], "signed-in");
    assert!(anonymous["signed_in_as"].is_null());
    let gate = account.join("hold-account");
    std::fs::write(&gate, "").unwrap();
    let missed = refresh(&mut peer);
    std::fs::remove_file(gate).unwrap();
    assert_eq!(missed["state"], "signed-in");
    assert_eq!(missed["signed_in_as"], Value::Null);
    write_stub_account(&account, "new@example.org");
    assert_eq!(refresh(&mut peer)["signed_in_as"], "new@example.org");
}

#[test]
fn a_permission_mode_change_cannot_restore_a_rejected_claude_account() {
    let dir = TempDir::new();
    let script = json!({"rules":[{"contains":"Review","steps":[
        {"step":"ask_user_question","id":"review","questions":[{"header":"Draft","question":"Keep the draft?",
            "options":[{"label":"Keep"},{"label":"Revise"}]}]},
        {"step":"permission_mode","mode":"plan"}
    ]}]});
    let (_lever, mut peer) = configured_parent_in(&dir.0, script, &dir.0, &[], NO_CLAUDE_SIGN_IN);
    peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let account = dir.0.join("account");
    let (thread, turn) = send_to(&mut peer, None, Some("claude-code"), "Review", &dir.0);
    let waiting = read_until(&mut peer, |f| f["event"] == "request" && f["state"] == "waiting");
    let status = |peer: &mut UnixStream| call(peer, json!({"op":"instances"}))["instances"][0].clone();
    assert_eq!(status(&mut peer)["signed_in_as"], "person@example.org");
    std::fs::write(account.join("account.json"), r#"{"tokenSource":"none"}"#).unwrap();
    let refresh = |peer: &mut UnixStream| call(peer, json!({"op":"check-instances"}))["instances"][0].clone();
    assert_eq!(refresh(&mut peer)["state"], "not-signed-in");
    let answer = json!({"op":"answer","thread":thread,"request":waiting["request"],"answer":"option-1"});
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
    assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "done");
    assert_eq!(resume(&mut peer, &thread)["mode"], "plan");
    let changed = status(&mut peer);
    assert_eq!(changed["state"], "not-signed-in");
    assert!(changed["signed_in_as"].is_null());
    let gate = account.join("hold-account");
    std::fs::write(&gate, "").unwrap();
    assert_eq!(refresh(&mut peer)["state"], "not-signed-in");
    std::fs::remove_file(gate).unwrap();
    write_stub_account(&account, "new@example.org");
    let (new, turn) = send_to(&mut peer, None, Some("claude-code"), "Hello", &dir.0);
    assert_eq!(turn_events(&mut peer, &new, turn).last().unwrap()["event"], "done");
    assert_eq!(status(&mut peer)["signed_in_as"], "new@example.org");
}

#[test]
fn a_fresh_model_lookup_reports_named_anonymous_and_signed_out_claude_accounts() {
    let dir = TempDir::new();
    let (_lever, mut peer) = configured_parent_in(&dir.0, json!({}), &dir.0, &[], NO_CLAUDE_SIGN_IN);
    peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let account = dir.0.join("account/account.json");
    for (reply, state, name) in [
        (json!({"tokenSource":"oauth"}), "signed-in", Value::Null),
        (json!({"tokenSource":"none"}), "not-signed-in", Value::Null),
        (
            json!({"tokenSource":"oauth","email":"new@example.org"}),
            "signed-in",
            json!("new@example.org"),
        ),
    ] {
        std::fs::write(&account, reply.to_string()).unwrap();
        let models = call(
            &mut peer,
            json!({"op":"models","instance":"claude-code","refresh":true}),
        );
        assert_eq!(models["reply"], "models");
        let status = &call(&mut peer, json!({"op":"instances"}))["instances"][0];
        assert_eq!(status["state"], state);
        assert_eq!(status["signed_in_as"], name);
    }
}

#[test]
fn a_session_started_before_a_launch_edit_cannot_answer_the_new_sign_in_check() {
    let dir = TempDir::new();
    let (_lever, mut peer) = configured_parent_in(&dir.0, json!({}), &dir.0, &[], NO_CLAUDE_SIGN_IN);
    peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut instance = call(&mut peer, json!({"op":"instances"}))["instances"][0].clone();
    assert_eq!(instance["signed_in_as"], "person@example.org");
    let hold = dir.0.join("account/hold-init");
    std::fs::write(&hold, "").unwrap();
    let (thread, turn) = send_to(&mut peer, None, None, "Hello", &dir.0);
    common::wait_until("the original session to start", || {
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|v| v["event"] == "spawn" && v["no_session_persistence"] == false)
    });
    let other = dir.0.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("hold-account"), "").unwrap();
    instance["config_dir"] = json!(other);
    let saved = call(&mut peer, json!({"op":"update-instance","instance":instance}));
    assert_eq!(saved["instance"]["state"], "checking-sign-in");
    assert!(saved["instance"]["signed_in_as"].is_null());
    std::fs::remove_file(hold).unwrap();
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let settled = call(&mut peer, json!({"op":"instances"}));
    assert_eq!(settled["instances"][0]["state"], "sign-in-unknown");
    assert!(settled["instances"][0]["signed_in_as"].is_null());
    let invalid = call(
        &mut peer,
        json!({"op":"send","thread":thread,"mode":"read-only","text":"Hello"}),
    );
    assert_eq!(invalid["code"], "invalid-mode");
    let blocked = call(&mut peer, json!({"op":"send","thread":thread,"text":"Hello"}));
    assert_eq!(blocked["code"], "refused");
    assert!(blocked["message"].as_str().unwrap().contains("Check harnesses"));
}

#[test]
fn claude_probe_reports_signed_in_as_five_modes_models_efforts_commands_and_streams_turn() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "context_usage":{"totalTokens":720,"maxTokens":1000,"autoCompactThreshold":900,"isAutoCompactEnabled":true,"categories":["private breakdown"]},
            "rules": [{
                "contains": "hello",
                "steps": [
                    { "step": "tool_call", "id": "tu_read_1", "tool": "Read", "input": { "file_path": "/tmp/demo.rs" }, "ask": false, "output": "fn main() {}" },
                    { "step": "text", "text": "Hello back from Claude!" }
                ]
            }]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);

    let inst = wait_for_instance_state(&mut person, "claude-code", "signed-in");
    assert_eq!(inst["signed_in_as"], "person@example.org");
    assert_eq!(inst["version"], "2.1.337");

    write_frame(&mut person, &json!({ "op": "models", "instance": "claude-code" })).unwrap();
    let models = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(models["reply"], "models", "{models}");
    let mode_ids: Vec<&str> = models["modes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(mode_ids, ["ask-first", "accept-edits", "auto", "plan", "full-access"]);
    assert_eq!(models["models"].as_array().unwrap().len(), 3);

    write_frame(
        &mut person,
        &json!({ "op": "efforts", "instance": "claude-code", "model": "default" }),
    )
    .unwrap();
    let efforts = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(efforts["reply"], "efforts", "{efforts}");
    assert_eq!(efforts["efforts"].as_array().unwrap().len(), 5);

    write_frame(&mut person, &json!({ "op": "commands", "instance": "claude-code" })).unwrap();
    let cmds = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(cmds["reply"], "commands", "{cmds}");
    let cmds_arr = if cmds["known"] == true {
        cmds["commands"].as_array().unwrap().clone()
    } else {
        let ev = read_until(&mut person, |f| f["event"] == "commands");
        ev["commands"].as_array().unwrap().clone()
    };
    assert!(cmds_arr.iter().any(|c| c["name"] == "compact"));

    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "hello", &workdir);
    let events = turn_events(&mut person, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(text_of(&events), "Hello back from Claude!");
    let usage = read_until(&mut person, |f| f["event"] == "commands" && f["thread"] == thread);
    assert!(
        usage["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cmd| cmd["name"] == "compact"
                && cmd["description"]
                    .as_str()
                    .unwrap()
                    .contains("720 of 1000 tokens used · 280 left")),
        "{usage}"
    );
    assert!(!usage.to_string().contains("private breakdown"));
    assert_eq!(common::resume(&mut person, &thread)["mode"], "auto");
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "act" && e["kind"] == "read" && e["state"] == "done"),
        "expected completed read act: {events:?}"
    );
}

#[test]
fn claude_requests_support_once_always_with_session_scope_and_no_settings_writes_and_refuse() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(workdir.join(".claude")).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [
                {
                    "contains": "bash_once",
                    "steps": [
                        {
                            "step": "tool_call",
                            "id": "tu_b_1",
                            "tool": "Bash",
                            "input": { "command": "echo first" },
                            "suggestions": [
                                { "type": "addRules", "rules": [{ "toolName": "Bash" }], "behavior": "allow", "destination": "localSettings" },
                                { "type": "setMode", "mode": "acceptEdits", "destination": "session" }
                            ],
                            "output": "first ok"
                        },
                        { "step": "text", "text": "bash1 done" }
                    ]
                },
                {
                    "contains": "bash_always",
                    "steps": [
                        {
                            "step": "tool_call",
                            "id": "tu_b_2",
                            "tool": "Bash",
                            "input": { "command": "echo second" },
                            "suggestions": [
                                { "type": "addRules", "rules": [{ "toolName": "Bash" }], "behavior": "allow", "destination": "localSettings" },
                                { "type": "setMode", "mode": "acceptEdits", "destination": "session" }
                            ],
                            "output": "second ok"
                        },
                        { "step": "text", "text": "bash2 done" }
                    ]
                },
                {
                    "contains": "bash_after_always",
                    "steps": [
                        {
                            "step": "tool_call",
                            "id": "tu_b_3",
                            "tool": "Bash",
                            "input": { "command": "echo third" },
                            "suggestions": [],
                            "output": "third ok"
                        },
                        { "step": "text", "text": "bash3 auto ok" }
                    ]
                },
                {
                    "contains": "bash_refuse",
                    "steps": [
                        {
                            "step": "tool_call",
                            "id": "tu_b_4",
                            "tool": "Write",
                            "input": { "file_path": "/tmp/denied.txt", "content": "x" },
                            "suggestions": [],
                            "output": "should not run"
                        },
                        { "step": "text", "text": "handled refusal" }
                    ]
                }
            ]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    write_frame(&mut person, &json!({"op":"set-default-mode","mode":"ask-first"})).unwrap();
    assert_eq!(
        read_until(&mut person, |f| f.get("reply").is_some())["reply"],
        "default-mode"
    );
    let (thread, turn1) = send_to(&mut person, None, Some("claude-code"), "bash_once", &workdir);
    let req1 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    let answers1: Vec<&str> = req1["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["answer"].as_str().unwrap())
        .collect();
    assert_eq!(answers1, ["once", "always", "no"]);
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req1["request"], "answer": "once" }),
    )
    .unwrap();
    let r = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(r["reply"], "ok");
    let ev1 = turn_events(&mut person, &thread, turn1);
    assert_eq!(text_of(&ev1), "bash1 done");

    let (_, turn2) = send_to(&mut person, Some(&thread), None, "bash_always", &workdir);
    let req2 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req2["request"], "answer": "always" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev2 = turn_events(&mut person, &thread, turn2);
    assert_eq!(text_of(&ev2), "bash2 done");

    let logs = live_log_entries(&log_path);
    let upd_entry = logs
        .iter()
        .find(|e| e["event"] == "updated_permissions")
        .expect("updated_permissions logged");
    let updates = upd_entry["updates"].as_array().unwrap();
    assert!(updates.iter().all(|u| u["type"] != "setMode"), "{upd_entry}");
    assert!(updates.iter().all(|u| u["destination"] == "session"), "{upd_entry}");
    assert!(!workdir.join(".claude/settings.local.json").exists());
    assert!(!cfg_dir.join("settings.json").exists());

    let resumed = resume(&mut person, &thread);
    assert_eq!(resumed["mode"], "ask-first");

    let (_, turn3) = send_to(&mut person, Some(&thread), None, "bash_after_always", &workdir);
    let ev3 = turn_events(&mut person, &thread, turn3);
    assert!(!ev3.iter().any(|e| e["event"] == "request"));
    assert_eq!(text_of(&ev3), "bash3 auto ok");

    let (_, turn4) = send_to(&mut person, Some(&thread), None, "bash_refuse", &workdir);
    let req4 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(req4["kind"], "edit");
    let answers4: Vec<&str> = req4["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["answer"].as_str().unwrap())
        .collect();
    assert_eq!(answers4, ["once", "no"]);
    assert!(req4["detail"].as_str().unwrap().contains("+x"), "{req4}");
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req4["request"], "answer": "always" }),
    )
    .unwrap();
    let refused_always = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(refused_always["reply"], "error");
    assert_eq!(refused_always["code"], "invalid-answer");
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req4["request"], "answer": "no" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev4 = turn_events(&mut person, &thread, turn4);
    assert!(
        ev4.iter().any(|e| e["event"] == "act" && e["state"] == "failed"),
        "{ev4:?}"
    );
    assert_eq!(text_of(&ev4), "handled refusal");
}

#[test]
fn claude_shows_the_whole_draft_after_a_command_before_the_person_answers() {
    let dir = TempDir::new();
    let prompt = format!(
        "Dear gardeners,\n\n{}\n\nThe Maple Street volunteers\n\nKeep the invitation?",
        "Bring seeds to the library on Saturday at 10 am. ".repeat(19)
    );
    let (lever, mut peer) = configured_parent(
        &dir.0,
        json!({"default_steps":[
            {"step":"tool_call","tool":"Bash","id":"time","ask":false,
                "input":{"command":"printf 'Saturday at 10 am'"},"output":"Saturday at 10 am"},
            {"step":"emit","message":{"type":"assistant","message":{"role":"assistant",
                "content":[{"type":"thinking","thinking":"Preparing the invitation."}]}}},
            {"step":"ask_user_question","id":"review","questions":[{"header":"Draft","question":prompt,
                "options":[{"label":"Keep the draft"},{"label":"Make it shorter"}]}]}
        ]}),
    );
    let (thread, _) = send_to(&mut peer, None, Some("claude-code"), "Draft an invitation.", &dir.0);
    let waiting = read_until(&mut peer, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(waiting["questions"][0]["prompt"], prompt);
    let mut surface = handshake(&lever.surface);
    let page = resume(&mut surface, &thread);
    let turn = &page["turns"][0];
    assert_eq!(turn["acts"][0]["state"], "done");
    assert_eq!(turn["requests"][0]["questions"][0]["prompt"], prompt);
    assert!(turn["answer"].as_str().unwrap_or_default().is_empty());
    let output = dir.0.join("terminal");
    let mut terminal = std::process::Command::new(common::built_example("terminal-client"))
        .env("CROWBAR_LEVER_SOCKET", &lever.person)
        .current_dir(&dir.0)
        .args(["--resume", &thread])
        .stdin(std::process::Stdio::piped())
        .stderr(std::fs::File::create(&output).unwrap())
        .spawn()
        .unwrap();
    common::wait_until("the terminal to offer both choices", || {
        std::fs::read_to_string(&output)
            .unwrap_or_default()
            .contains("Make it shorter")
    });
    let shown = std::fs::read_to_string(output).unwrap();
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    terminal.wait().unwrap();
    assert!(shown.contains("Keep the draft"));
    assert_eq!(shown.matches(&prompt).count(), 1);
    let told = live_log_entries(&dir.0.join("account/instructions.jsonl"));
    assert!(
        told[0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("in the question itself")
    );
    let launches = live_log_entries(&dir.0.join("log"));
    let session = launches
        .iter()
        .find(|e| e["event"] == "spawn" && e["no_session_persistence"] == false)
        .unwrap();
    assert!(
        session["argv"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == "--thinking-display=summarized")
    );
}

#[test]
fn claude_ask_user_question_supports_single_select_multi_question_and_decline() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [
                {
                    "contains": "single_q",
                    "steps": [{
                        "step": "ask_user_question",
                        "id": "tu_q1",
                        "questions": [{
                            "question": "Pick a color?",
                            "header": "Color",
                            "multiSelect": false,
                            "options": [
                                { "label": "Blue", "description": "Sky" },
                                { "label": "Red", "description": "Fire" }
                            ]
                        }]
                    }]
                },
                {
                    "contains": "multi_q",
                    "steps": [{
                        "step": "ask_user_question",
                        "id": "tu_q2",
                        "questions": [
                            {
                                "question": "Which runtime?",
                                "header": "Runtime",
                                "multiSelect": false,
                                "options": [
                                    { "label": "Rust", "description": "Fast" },
                                    { "label": "Python", "description": "Scripted" }
                                ]
                            },
                            {
                                "question": "Extra checks?",
                                "header": "Checks",
                                "multiSelect": true,
                                "options": [
                                    { "label": "Clippy", "description": "Lint" },
                                    { "label": "Fuzz", "description": "Fuzzing" }
                                ]
                            }
                        ]
                    }]
                }
            ]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            None,
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn1) = send_to(&mut person, None, Some("claude-code"), "single_q", &workdir);
    let req1 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(req1["kind"], "question");
    assert_eq!(req1["questions"].as_array().unwrap().len(), 1);
    assert_eq!(req1["answers"][0]["answer"], "option-1");
    assert_eq!(req1["answers"][0]["name"], "Blue");
    assert!(req1["questions"][0].get("answer").is_none(), "{req1}");
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req1["request"], "answer": "option-1" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev1 = turn_events(&mut person, &thread, turn1);
    assert!(
        ev1.iter()
            .any(|e| e["event"] == "request" && e["request"] == req1["request"] && e["answer"] == "Blue"),
        "expected single-choice question answer to persist human label: {ev1:?}"
    );
    let answered = |events: &[Value], request: &Value| -> Value {
        events
            .iter()
            .find(|e| e["event"] == "request" && e["request"] == *request && e["state"] == "answered")
            .unwrap_or_else(|| panic!("no answered request in {events:?}"))
            .clone()
    };
    let done1 = answered(&ev1, &req1["request"]);
    assert_eq!(done1["questions"][0]["answer"], "Blue");
    assert!(text_of(&ev1).contains("\"Pick a color?\":\"Blue\""), "{ev1:?}");

    let (_, turn2) = send_to(&mut person, Some(&thread), None, "multi_q", &workdir);
    let req2 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(req2["questions"].as_array().unwrap().len(), 2);
    write_frame(
        &mut person,
        &json!({
            "op": "answer",
            "thread": thread,
            "request": req2["request"],
            "answer": "reply",
            "responses": {
                "q-1": "Rust",
                "q-2": "Clippy, Fuzz"
            }
        }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev2 = turn_events(&mut person, &thread, turn2);
    let txt2 = text_of(&ev2);
    assert!(txt2.contains("\"Which runtime?\":\"Rust\""), "{txt2}");
    assert!(txt2.contains("\"Extra checks?\":\"Clippy, Fuzz\""), "{txt2}");
    let done2 = answered(&ev2, &req2["request"]);
    assert_eq!(done2["answer"], "Runtime: Rust; Checks: Clippy, Fuzz");
    assert_eq!(done2["questions"][0]["answer"], "Rust");
    assert_eq!(done2["questions"][1]["answer"], "Clippy, Fuzz");

    let (_, turn3) = send_to(&mut person, Some(&thread), None, "single_q", &workdir);
    let req3 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req3["request"], "answer": "no" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev3 = turn_events(&mut person, &thread, turn3);
    assert_eq!(text_of(&ev3), "Question skipped.");
    let done3 = answered(&ev3, &req3["request"]);
    assert_eq!(done3["answer"], "no");
    assert!(done3["questions"][0].get("answer").is_none(), "{done3}");
    let saved = resume(&mut person, &thread);
    for (turn, done) in [(0, &done1), (1, &done2), (2, &done3)] {
        assert_eq!(
            saved["turns"][turn]["requests"][0]["questions"], done["questions"],
            "{saved}"
        );
    }

    let (_, turn4) = send_to(&mut person, Some(&thread), None, "multi_q", &workdir);
    let req4 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    common::refuse_writes(&db, "UPDATE OF state ON requests");
    write_frame(
        &mut person,
        &json!({
            "op": "answer",
            "thread": thread,
            "request": req4["request"],
            "answer": "reply",
            "responses": { "q-1": "Go", "q-2": "Miri" }
        }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let done4 = answered(&turn_events(&mut person, &thread, turn4), &req4["request"]);
    assert_eq!(done4["questions"][0]["answer"], "Go", "{done4}");
    assert_eq!(done4["questions"][1]["answer"], "Miri", "{done4}");
    let shown = resume(&mut person, &thread);
    assert_eq!(
        shown["turns"][3]["requests"][0]["questions"], done4["questions"],
        "{shown}"
    );
    db.execute_batch("DROP TRIGGER refused").unwrap();
    common::wait_until("the answers to be saved", || {
        let kept: String = db
            .query_row(
                "SELECT questions FROM requests WHERE id = ?1 AND state = 'answered'",
                [req4["request"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap_or_default();
        serde_json::from_str::<Value>(&kept).is_ok_and(|kept| kept == done4["questions"])
    });
}

#[test]
fn claude_exit_plan_mode_exits_to_ask_first_on_approve_and_stays_in_plan_on_refuse() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [{
                "contains": "make a plan",
                "steps": [
                    { "step": "exit_plan_mode", "id": "tu_plan_1", "plan": "- Step one\n- Step two" }
                ]
            }]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            None,
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn1) = send_to(&mut person, None, Some("claude-code"), "make a plan", &workdir);
    let req1 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(req1["kind"], "plan");
    assert_eq!(req1["detail"], "- Step one\n- Step two");
    let answers: Vec<&str> = req1["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["answer"].as_str().unwrap())
        .collect();
    assert_eq!(answers, ["once", "no"]);

    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req1["request"], "answer": "no" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev1 = turn_events(&mut person, &thread, turn1);
    assert_eq!(text_of(&ev1), "Plan refused; staying in plan mode.");

    write_frame(
        &mut person,
        &json!({ "op": "set-mode", "thread": thread, "mode": "plan" }),
    )
    .unwrap();
    assert_eq!(
        read_until(&mut person, |f| f.get("reply").is_some())["reply"],
        "mode-set"
    );

    let (_, turn2) = send_to(&mut person, Some(&thread), None, "make a plan", &workdir);
    let req2 = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req2["request"], "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let mut ev2 = Vec::new();
    loop {
        let frame = read_frame(&mut person).unwrap();
        if frame["thread"] != thread {
            continue;
        }
        let finished = frame["turn"] == turn2
            && ["done", "stopped", "failed", "interrupted"]
                .iter()
                .any(|end| frame["event"] == *end);
        ev2.push(frame);
        if finished {
            break;
        }
    }
    assert_eq!(text_of(&ev2), "Plan approved and executing.");
    assert!(
        ev2.iter()
            .any(|e| e["event"] == "thread-updated" && e["mode"] == "ask-first"),
        "expected mode sync back to ask-first after approving plan: {ev2:?}"
    );
    let resumed = resume(&mut person, &thread);
    assert_eq!(resumed["mode"], "ask-first");
}

#[test]
fn claude_stop_interrupts_running_turn_and_waiting_requests() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [
                {
                    "contains": "sleep_turn",
                    "steps": [{ "step": "sleep_ms", "ms": 30000 }]
                },
                {
                    "contains": "ask_turn",
                    "steps": [{ "step": "tool_call", "id": "tu_s_1", "tool": "Bash", "input": { "command": "sleep 99" } }]
                }
            ]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            None,
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn1) = send_to(&mut person, None, Some("claude-code"), "sleep_turn", &workdir);
    write_frame(&mut person, &json!({ "op": "stop", "thread": thread })).unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev1 = turn_events(&mut person, &thread, turn1);
    assert_eq!(ev1.last().unwrap()["event"], "stopped", "{ev1:?}");

    let (_, turn2) = send_to(&mut person, Some(&thread), None, "ask_turn", &workdir);
    let req = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(&mut person, &json!({ "op": "stop", "thread": thread })).unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev2 = turn_events(&mut person, &thread, turn2);
    assert!(
        ev2.iter()
            .any(|e| e["event"] == "request" && e["request"] == req["request"] && e["state"] == "withdrawn"),
        "expected waiting request withdrawn on Stop: {ev2:?}"
    );
    assert_eq!(ev2.last().unwrap()["event"], "stopped", "{ev2:?}");
}

#[test]
fn claude_mid_turn_steer_is_accepted_and_recorded() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [{
                "contains": "wait_steer",
                "steps": [
                    { "step": "text", "text": "Working..." },
                    { "step": "await_steer", "timeout_ms": 5000, "reply_prefix": "Took steer: " }
                ]
            }]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            None,
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "wait_steer", &workdir);
    let _ = read_until(&mut person, |f| f["event"] == "text");

    write_frame(
        &mut person,
        &json!({ "op": "send", "thread": thread, "text": "change course" }),
    )
    .unwrap();
    let steer_reply = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(steer_reply["reply"], "queued", "{steer_reply}");
    let ev = turn_events(&mut person, &thread, turn);
    assert!(text_of(&ev).contains("Took steer: change course"), "{ev:?}");
    let resumed = resume(&mut person, &thread);
    assert_eq!(resumed["turns"][0]["steered"][0]["text"], "change course");
}

#[test]
fn claude_stop_cancels_queued_steer_and_normal_completion_cancels_before_drain() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [
                {
                    "contains": "stop_before_steer",
                    "steps": [
                        { "step": "text", "text": "Holding..." },
                        { "step": "sleep_ms", "ms": 30000 }
                    ]
                },
                {
                    "contains": "hold_ask",
                    "steps": [
                        { "step": "text", "text": "Asking..." },
                        { "step": "tool_call", "id": "tu_hold", "tool": "Bash", "input": { "command": "echo hold" } },
                        { "step": "text", "text": "Finished first." }
                    ]
                },
                {
                    "contains": "follow_up_turn",
                    "steps": [{ "step": "text", "text": "Ran after cancel!" }]
                }
            ]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let wait_log_event = |target_event: &str, min_count: usize| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            let count = live_log_entries(&log_path)
                .into_iter()
                .filter(|e| e["event"].as_str() == Some(target_event))
                .count();
            if count >= min_count {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        panic!("timed out waiting for {min_count} {target_event} log entries");
    };

    let mut steerer = handshake(&lever.person);
    let (thread, turn1) = send_to(&mut person, None, Some("claude-code"), "stop_before_steer", &workdir);
    let _ = read_until(&mut person, |f| f["event"] == "text");
    write_frame(
        &mut steerer,
        &json!({ "op": "send", "thread": thread, "text": "never_should_run" }),
    )
    .unwrap();
    wait_log_event("steer_queued", 1);

    write_frame(&mut person, &json!({ "op": "stop", "thread": thread })).unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let steer_reply1 = read_until(&mut steerer, |f| f.get("reply").is_some());
    assert_eq!(steer_reply1["reply"], "queued", "{steer_reply1}");
    let ev1 = turn_events(&mut person, &thread, turn1);
    assert!(
        ev1.iter().any(|e| e["event"] == "queued" && e["state"] == "dropped"),
        "expected dropped steer event on Stop: {ev1:?}"
    );
    assert_eq!(ev1.last().unwrap()["event"], "stopped", "{ev1:?}");

    let logs1 = live_log_entries(&log_path);
    assert!(
        logs1
            .iter()
            .any(|e| e["event"] == "interrupt" && e["cancel_queued"] == true),
        "expected interrupt with cancel_queued: true: {logs1:?}"
    );
    let resumed1 = resume(&mut person, &thread);
    assert_eq!(resumed1["turns"].as_array().unwrap().len(), 1);
    assert!(
        resumed1["turns"][0]["steered"].as_array().is_none_or(Vec::is_empty),
        "{resumed1}"
    );

    let (_, turn2) = send_to(&mut person, Some(&thread), None, "hold_ask", &workdir);
    let req = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut steerer,
        &json!({ "op": "send", "thread": thread, "text": "follow_up_turn" }),
    )
    .unwrap();
    wait_log_event("steer_queued", 2);

    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req["request"], "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let steer_queued = read_until(&mut steerer, |f| f.get("reply").is_some());
    assert_eq!(steer_queued["reply"], "queued", "{steer_queued}");
    let ev2 = turn_events(&mut person, &thread, turn2);
    assert!(text_of(&ev2).contains("Finished first."), "{ev2:?}");

    let ev3 = turn_events(&mut person, &thread, 3);
    assert!(text_of(&ev3).contains("Ran after cancel!"), "{ev3:?}");

    let logs2 = live_log_entries(&log_path);
    assert!(
        logs2
            .iter()
            .any(|e| e["event"] == "cancel_async_message" && e["cancelled"] == true),
        "expected cancel_async_message confirmation in logs: {logs2:?}"
    );
}

#[test]
fn claude_model_effort_and_all_five_modes_switch_cleanly() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [{
                "contains": "state?",
                "steps": [{ "step": "report_state", "prefix": "STATE: " }]
            }]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, t1) = send_to(&mut person, None, Some("claude-code"), "state?", &workdir);
    assert_eq!(turn_events(&mut person, &thread, t1).last().unwrap()["event"], "done");

    write_frame(
        &mut person,
        &json!({ "op": "set-effort", "thread": thread, "effort": "xhigh" }),
    )
    .unwrap();
    assert_eq!(
        read_until(&mut person, |f| f.get("reply").is_some())["reply"],
        "effort-set"
    );

    write_frame(
        &mut person,
        &json!({ "op": "set-model", "thread": thread, "model": "sonnet" }),
    )
    .unwrap();
    assert_eq!(
        read_until(&mut person, |f| f.get("reply").is_some())["reply"],
        "model-set"
    );

    write_frame(
        &mut person,
        &json!({ "op": "set-effort", "thread": thread, "effort": "xhigh" }),
    )
    .unwrap();
    assert_eq!(
        read_until(&mut person, |f| f.get("reply").is_some())["code"],
        "invalid-effort"
    );

    write_frame(
        &mut person,
        &json!({ "op": "set-effort", "thread": thread, "effort": "high" }),
    )
    .unwrap();
    assert_eq!(
        read_until(&mut person, |f| f.get("reply").is_some())["reply"],
        "effort-set"
    );

    for mode in ["accept-edits", "auto", "plan", "full-access", "ask-first"] {
        write_frame(
            &mut person,
            &json!({ "op": "set-mode", "thread": thread, "mode": mode }),
        )
        .unwrap();
        let r = read_until(&mut person, |f| f.get("reply").is_some());
        assert_eq!(r["reply"], "mode-set", "mode={mode}: {r}");
    }

    write_frame(
        &mut person,
        &json!({ "op": "set-mode", "thread": thread, "mode": "accept-edits" }),
    )
    .unwrap();
    assert_eq!(
        read_until(&mut person, |f| f.get("reply").is_some())["reply"],
        "mode-set"
    );

    let (_, t2) = send_to(&mut person, Some(&thread), None, "state?", &workdir);
    let ev2 = turn_events(&mut person, &thread, t2);
    assert_eq!(
        text_of(&ev2),
        "STATE: model=sonnet mode=acceptEdits effort=high prior_turns=1"
    );
}

#[test]
fn claude_resumes_same_uuid_after_lever_restart_and_falls_back_afresh_when_missing() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "default_steps": [{ "step": "report_state", "prefix": "S: " }]
        }),
    );
    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );

    let thread = {
        let lever = RunningLever::start_raw(
            &dir.0,
            my_uid(),
            my_uid(),
            &["--settings".into(), settings.to_str().unwrap().into()],
            &[],
        );
        let mut person = handshake(&lever.person);
        wait_for_instance_state(&mut person, "claude-code", "signed-in");
        let (thread, t1) = send_to(&mut person, None, Some("claude-code"), "first turn", &workdir);
        let ev1 = turn_events(&mut person, &thread, t1);
        assert_eq!(text_of(&ev1), "S: model=default mode=auto effort= prior_turns=0");
        thread
    };

    {
        let lever = RunningLever::start_raw(
            &dir.0,
            my_uid(),
            my_uid(),
            &["--settings".into(), settings.to_str().unwrap().into()],
            &[],
        );
        let mut person = handshake(&lever.person);
        wait_for_instance_state(&mut person, "claude-code", "signed-in");
        let (_, t2) = send_to(&mut person, Some(&thread), None, "second turn", &workdir);
        let ev2 = turn_events(&mut person, &thread, t2);
        assert_eq!(text_of(&ev2), "S: model=default mode=auto effort= prior_turns=1");

        let logs = live_log_entries(&log_path);
        let spawns: Vec<&Value> = logs
            .iter()
            .filter(|e| e["event"] == "spawn" && e["no_session_persistence"] == false)
            .collect();
        assert_eq!(spawns.len(), 2, "{spawns:?}");
        assert_eq!(spawns[0]["session_id"], spawns[1]["session_id"]);
        assert_eq!(spawns[1]["resumed"], true);
    }

    std::fs::remove_dir_all(cfg_dir.join("projects")).unwrap();
    {
        let lever = RunningLever::start_raw(
            &dir.0,
            my_uid(),
            my_uid(),
            &["--settings".into(), settings.to_str().unwrap().into()],
            &[],
        );
        let mut person = handshake(&lever.person);
        wait_for_instance_state(&mut person, "claude-code", "signed-in");
        let (_, t3) = send_to(&mut person, Some(&thread), None, "third turn", &workdir);
        let ev3 = turn_events(&mut person, &thread, t3);
        assert!(
            ev3.iter()
                .any(|e| { e["event"] == "note" && e["text"].as_str().is_some_and(|t| t.contains("began a new one")) }),
            "expected afresh note on missing session fallback: {ev3:?}"
        );
        assert_eq!(text_of(&ev3), "S: model=default mode=auto effort= prior_turns=0");
    }
}

#[test]
fn claude_subagent_lifecycle_streams_acts_requests_and_stops() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [
                {
                    "contains": "run_sub",
                    "steps": [
                        {
                            "step": "subagent",
                            "task_id": "task_sub_1",
                            "tool_use_id": "tu_agent_1",
                            "description": "Check config",
                            "prompt": "Read Cargo.toml",
                            "steps": [
                                { "step": "tool_call", "id": "tu_child_1", "tool": "Bash", "input": { "command": "ls" }, "output": "Cargo.toml" },
                                { "step": "text", "text": "Found Cargo.toml" }
                            ]
                        },
                        { "step": "text", "text": "Subagent finished." }
                    ]
                },
                {
                    "contains": "stop_sub",
                    "steps": [
                        {
                            "step": "subagent",
                            "task_id": "task_sub_2",
                            "tool_use_id": "tu_agent_2",
                            "description": "Long task",
                            "prompt": "Wait here",
                            "steps": [
                                { "step": "sleep_ms", "ms": 30000 }
                            ]
                        }
                    ]
                }
            ]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            None,
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, t1) = send_to(&mut person, None, Some("claude-code"), "run_sub", &workdir);
    let req = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    let req_sub_id = req["subagent"]
        .as_str()
        .expect("subagent attribution on request")
        .to_string();
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req["request"], "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev1 = turn_events(&mut person, &thread, t1);
    assert!(
        ev1.iter()
            .any(|e| e["event"] == "subagent-text" && e["text"] == "Found Cargo.toml"),
        "{ev1:?}"
    );
    assert!(
        ev1.iter().any(|e| e["event"] == "subagent"
            && e["subagent"] == req_sub_id
            && e["state"] == "done"
            && e["title"] == "Check config"),
        "{ev1:?}"
    );
    assert_eq!(text_of(&ev1), "Subagent finished.");

    let (_, t2) = send_to(&mut person, Some(&thread), None, "stop_sub", &workdir);
    let sub_ev = read_until(&mut person, |f| f["event"] == "subagent" && f["state"] == "working");
    let sub_id = sub_ev["subagent"].as_str().unwrap().to_string();
    write_frame(&mut person, &json!({ "op": "stop", "thread": thread })).unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");
    let ev2 = turn_events(&mut person, &thread, t2);
    assert!(
        ev2.iter()
            .any(|e| e["event"] == "subagent" && e["subagent"] == sub_id && e["state"] == "stopped"),
        "{ev2:?}"
    );
}

#[test]
fn claude_crowbar_mcp_keeps_auth_off_argv_and_env_and_auto_allows_root_without_double_prompt() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [{
                "contains": "mcp_test",
                "steps": [
                    {
                        "step": "call_mcp",
                        "id": "tu_mcp_ctx",
                        "server": "crowbar",
                        "tool": "desktop_context",
                        "arguments": {},
                        "ask": true
                    },
                    {
                        "step": "call_mcp",
                        "id": "tu_mcp_root",
                        "server": "crowbar",
                        "tool": "run_as_root",
                        "arguments": { "argv": ["true"] },
                        "ask": true
                    },
                    {
                        "step": "call_mcp",
                        "id": "tu_mcp_proj",
                        "server": "crowbar",
                        "tool": "make_project",
                        "arguments": { "name": "mcpdemo", "place": workdir },
                        "ask": true
                    },
                    { "step": "text", "text": "MCP complete" }
                ]
            }]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &[
            "--settings".into(),
            settings.to_str().unwrap().into(),
            "--fulcrum-wayland-socket".into(),
            fulcrum.socket.to_str().unwrap().into(),
        ],
        &[("CLAUDECODE", "ambient-host-should-be-scrubbed")],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "mcp_test", &workdir);
    let req = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(req["title"], "crowbar_make_project", "{req}");
    assert!(!req["title"].as_str().unwrap().contains("mcp__"));
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req["request"], "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person, |f| f.get("reply").is_some())["reply"], "ok");

    let ev = turn_events(&mut person, &thread, turn);
    assert_eq!(ev.last().unwrap()["event"], "done", "{ev:?}");
    assert_eq!(text_of(&ev), "MCP complete");
    assert!(workdir.join("mcpdemo").is_dir());

    let logs = live_log_entries(&log_path);
    let thread_spawn = logs
        .iter()
        .find(|e| e["event"] == "spawn" && e["no_session_persistence"] == false)
        .unwrap();
    assert_eq!(thread_spawn["has_crowbar_mcp_auth_env"], false);
    assert_eq!(thread_spawn["has_claudecode_env"], false);
    assert_eq!(thread_spawn["forward_subagent_text"], "1");
    assert_eq!(thread_spawn["mcp_config_mode"], 0o600);
    assert!(
        !thread_spawn["argv"].to_string().contains("CROWBAR_MCP_AUTH"),
        "{thread_spawn}"
    );
    assert!(!cfg_dir.join("settings.json").exists());
}

#[test]
fn claude_mid_turn_exit_ends_turn_withdraws_request_and_cleans_0600_mcp_config() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [
                {
                    "contains": "crash_now",
                    "steps": [{ "step": "exit_mid_turn", "code": 1 }]
                },
                {
                    "contains": "ask_then_next",
                    "steps": [{ "step": "sleep_ms", "ms": 100 }]
                }
            ]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "crash_now", &workdir);
    let ev = turn_events(&mut person, &thread, turn);
    assert_eq!(ev.last().unwrap()["event"], "interrupted", "{ev:?}");

    let logs = live_log_entries(&log_path);
    let mcp_path = logs
        .iter()
        .find(|e| e["event"] == "spawn" && e["no_session_persistence"] == false)
        .and_then(|e| e["mcp_config_path"].as_str())
        .map(std::path::PathBuf::from)
        .expect("mcp_config_path recorded");
    common::wait_until("0600 MCP config file removed after harness exit", || !mcp_path.exists());
}

#[test]
fn claude_rejects_versions_older_than_2_1_285() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let script_path = common::write_script(&dir.0, &json!({ "version": "2.1.284 (Claude Code)" }));

    let mut inst = claude_instance_json("claude-code", "Claude Code", &script_path, None, Some(&cfg_dir));
    inst["env"]["STUB_CLAUDE_VERSION"] = json!("2.1.284 (Claude Code)");
    let settings = write_claude_settings(&dir.0, json!([inst]));

    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);

    let probed = wait_for_instance_state(&mut person, "claude-code", "unsupported-version");
    assert_eq!(probed["version"], "2.1.284");

    write_frame(
        &mut person,
        &json!({ "op": "send", "thread": null, "instance": "claude-code", "text": "hi", "cwd": workdir }),
    )
    .unwrap();
    let err = read_frame(&mut person).unwrap();
    assert_eq!(err["reply"], "error");
    assert_eq!(err["code"], "unsupported-version", "{err}");
}

#[test]
fn claude_two_instances_keep_separate_config_dir_and_sign_in() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_one = dir.0.join("cfg-one");
    let cfg_two = dir.0.join("cfg-two");
    write_stub_account(&cfg_one, "one@example.org");
    write_stub_account(&cfg_two, "two@example.org");
    let log_one = dir.0.join("stub-one.log");
    let log_two = dir.0.join("stub-two.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({ "default_steps": [{ "step": "text", "text": "isolated reply" }] }),
    );

    let mut first = claude_instance_json(
        "claude-code",
        "Claude Personal",
        &script_path,
        Some(&log_one),
        Some(&cfg_one),
    );
    let mut second = claude_instance_json(
        "claude-work",
        "Claude Work",
        &script_path,
        Some(&log_two),
        Some(&cfg_two),
    );
    let extra = dir.0.join("extra.txt");
    std::fs::write(&extra, "Use short words.").unwrap();
    first["args"].as_array_mut().unwrap().extend([
        json!("--thinking-display=omitted"),
        json!("--append-system-prompt"),
        json!("Use short lines."),
    ]);
    second["args"].as_array_mut().unwrap().extend([
        json!("--thinking-display"),
        json!("omitted"),
        json!(format!("--append-system-prompt-file={}", extra.display())),
    ]);
    let settings = write_claude_settings(&dir.0, json!([first, second]));
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);

    let i1 = wait_for_instance_state(&mut person, "claude-code", "signed-in");
    let i2 = wait_for_instance_state(&mut person, "claude-work", "signed-in");
    assert_eq!(i1["signed_in_as"], "one@example.org");
    assert_eq!(i2["signed_in_as"], "two@example.org");

    let (t1, turn1) = send_to(&mut person, None, Some("claude-code"), "hi one", &workdir);
    assert_eq!(turn_events(&mut person, &t1, turn1).last().unwrap()["event"], "done");
    let (t2, turn2) = send_to(&mut person, None, Some("claude-work"), "hi two", &workdir);
    assert_eq!(turn_events(&mut person, &t2, turn2).last().unwrap()["event"], "done");

    std::fs::create_dir_all(dir.0.join("lever-home")).unwrap();
    let saved = common::ask_lever(
        &mut person,
        json!({"op":"agent-home","action":"edit","path":"global/skills/check/SKILL.md",
            "text":"---\nname: check\ndescription: Double check the examples.\n---\nRead each chapter."}),
    );
    assert_eq!(saved["result"], "saved", "{saved}");
    for instance in ["claude-code", "claude-work"] {
        let (thread, turn) = send_to(&mut person, None, Some(instance), "check", &workdir);
        let events = turn_events(&mut person, &thread, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    }
    for (log, expected, custom) in [
        (&log_one, &cfg_one, "Use short lines."),
        (&log_two, &cfg_two, "Use short words."),
    ] {
        let spawns = live_log_entries(log);
        let mut sessions = spawns
            .iter()
            .filter(|e| e["event"] == "spawn" && e["no_session_persistence"] == false);
        let session = sessions.next().unwrap();
        assert_eq!(session["claude_config_dir"], expected.to_str().unwrap());
        let args = session["argv"].to_string();
        assert!(args.contains("omitted") && !args.contains("summarized"), "{args}");
        let with_skills = sessions.next().unwrap();
        assert_eq!(with_skills["claude_config_dir"], expected.to_str().unwrap());
        let args = with_skills["argv"].to_string();
        assert!(args.contains("omitted") && !args.contains("summarized"));
        assert!(!args.contains("--append-system-prompt") && !args.contains("Double check the examples."));
        let told = live_log_entries(&expected.join("instructions.jsonl"));
        let text = told[0]["text"].as_str().unwrap();
        assert!(
            text.contains("in the question itself") && text.contains(custom),
            "{text}"
        );
        let listed = told[1]["text"].as_str().unwrap();
        assert_eq!(listed.matches("in the question itself").count(), 1);
        assert_eq!(listed.matches(custom).count(), 1);
        assert!(listed.contains(&format!("in the question itself.\n\n{custom}\n\n## Personal skills")));
        assert_eq!(listed.matches("Double check the examples.").count(), 1);
        assert!(!listed.contains("Read each chapter."));
    }
}

#[test]
fn claude_wire_protocol_never_exposes_claude_names_modes_or_internal_ids() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "rules": [{
                "contains": "audit",
                "steps": [
                    { "step": "tool_call", "id": "tu_audit_1", "tool": "Bash", "input": { "command": "echo audit" } },
                    { "step": "ask_user_question", "id": "tu_audit_q", "questions": [{ "question": "Proceed?", "header": "Q", "multiSelect": false, "options": [{ "label": "Yes", "description": "Go" }] }] },
                    { "step": "exit_plan_mode", "id": "tu_audit_plan", "plan": "- Item" },
                    {
                        "step": "subagent",
                        "task_id": "task_audit_sub",
                        "tool_use_id": "tu_audit_agent",
                        "description": "Audit",
                        "prompt": "Check",
                        "steps": [{ "step": "text", "text": "Sub done" }]
                    },
                    { "step": "text", "text": "All audited" }
                ]
            }]
        }),
    );

    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log_path),
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "audit", &workdir);
    let mut captured = Vec::new();
    loop {
        let frame = read_frame(&mut person).unwrap();
        captured.push(frame.clone());
        if frame["thread"] == thread && frame["event"] == "request" && frame["state"] == "waiting" {
            let answer = match frame["kind"].as_str() {
                Some("question") => "option-1",
                _ => "once",
            };
            write_frame(
                &mut person,
                &json!({ "op": "answer", "thread": thread, "request": frame["request"], "answer": answer }),
            )
            .unwrap();
        }
        if frame["thread"] == thread && frame["turn"] == turn && frame["event"] == "done" {
            break;
        }
    }

    let logs = live_log_entries(&log_path);
    let session_uuid = logs
        .iter()
        .find(|e| e["event"] == "spawn" && e["no_session_persistence"] == false)
        .and_then(|e| e["session_id"].as_str())
        .unwrap()
        .to_string();

    let forbidden = [
        "acceptEdits",
        "bypassPermissions",
        "dontAsk",
        "AskUserQuestion",
        "ExitPlanMode",
        "can_use_tool",
        "control_request",
        "mcp__crowbar__",
        "tu_audit_1",
        "tu_audit_q",
        "tu_audit_plan",
        "tu_audit_agent",
        "task_audit_sub",
        session_uuid.as_str(),
    ];
    for frame in &captured {
        assert_no_claude_internals(frame, &forbidden);
    }
    let resumed = resume(&mut person, &thread);
    assert_no_claude_internals(&resumed, &forbidden);
}

#[test]
fn claude_threads_first_title_is_written_by_its_small_model_in_a_run_that_saves_no_session() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg = dir.0.join("cfg");
    write_stub_account(&cfg, "one@example.org");
    let log = dir.0.join("stub.log");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "title": "\"Fixing the drawer flicker.\"",
            "default_steps": [{ "step": "text", "text": "the reply" }],
        }),
    );
    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            Some(&log),
            Some(&cfg)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn) = send_to(
        &mut person,
        None,
        Some("claude-code"),
        "why does the drawer flicker?",
        &workdir,
    );
    assert_eq!(turn_events(&mut person, &thread, turn).last().unwrap()["event"], "done");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let row = loop {
        write_frame(&mut person, &json!({ "op": "list" })).unwrap();
        let list = read_until(&mut person, |f| f.get("reply").is_some());
        let row = list["threads"]
            .as_array()
            .and_then(|rows| rows.iter().find(|t| t["thread"] == thread.as_str()))
            .cloned()
            .expect("the thread is listed");
        if row["title"] != "why does the drawer flicker?" && row.get("titling").is_none() {
            break row;
        }
        assert!(std::time::Instant::now() < deadline, "no title was written: {row}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(row["title"], "Fixing the drawer flicker");
    assert_eq!(transcripts(&cfg).len(), 1);

    let runs = live_log_entries(&dir.0.join("stub.log.titles"));
    let spawn = runs
        .iter()
        .find(|e| e["event"] == "spawn")
        .expect("a title run started");
    let argv: Vec<&str> = spawn["argv"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(argv.contains(&"--no-session-persistence"), "{argv:?}");
    assert!(!argv.iter().any(|arg| arg.starts_with("--thinking-display")));
    assert!(argv.contains(&r#"{"disableAllHooks":true}"#), "{argv:?}");
    let tools = argv.iter().position(|a| *a == "--tools").expect("--tools is given");
    assert_eq!(argv.get(tools + 1), Some(&""), "{argv:?}");
    // Lever passes `--strict-mcp-config` only when host `/etc/claude-code/managed-mcp.json` is absent.
    assert_eq!(
        argv.contains(&"--strict-mcp-config"),
        !Path::new("/etc/claude-code/managed-mcp.json").exists(),
        "{argv:?}"
    );
    assert_eq!(spawn["claude_config_dir"], cfg.to_str().unwrap());
    assert_eq!(spawn["has_crowbar_mcp_auth_env"], false);
    assert!(
        runs.iter().any(|e| e["event"] == "set_model" && e["model"] == "haiku"),
        "{runs:?}"
    );
    assert!(
        live_log_entries(&log)
            .iter()
            .filter(|e| e["event"] == "spawn")
            .all(|e| e["no_session_persistence"] == false || e["session_id"] == "00000000-0000-4000-8000-000000000000")
    );
    let resumed = resume(&mut person, &thread);
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 1, "{resumed}");
    assert_eq!(resumed["turns"][0]["answer"], "the reply");
}

#[test]
fn claude_regenerate_title_is_answered_at_once_and_holds_nothing_the_peer_sends_next() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg = dir.0.join("cfg");
    write_stub_account(&cfg, "one@example.org");
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "title": "A title from the Model",
            "regenerate_delay_ms": 30000,
            "default_steps": [{ "step": "text", "text": "the reply" }],
        }),
    );
    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            None,
            Some(&cfg)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "tidy my notes", &workdir);
    assert_eq!(turn_events(&mut person, &thread, turn).last().unwrap()["event"], "done");
    let listed_title = |person: &mut UnixStream| {
        write_frame(person, &json!({ "op": "list" })).unwrap();
        let list = read_until(person, |f| f["reply"] == "list");
        list["threads"][0].clone()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while listed_title(&mut person).get("titling").is_some() {
        assert!(std::time::Instant::now() < deadline, "the first title never came");
        std::thread::sleep(Duration::from_millis(20));
    }

    write_frame(&mut person, &json!({ "op": "regenerate-title", "thread": thread })).unwrap();
    write_frame(&mut person, &json!({ "op": "status" })).unwrap();
    let first = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(first["reply"], "ok", "{first}");
    let second = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(second["reply"], "status", "{second}");
    assert_eq!(
        listed_title(&mut person)["titling"],
        true,
        "the title is still being written"
    );

    write_frame(
        &mut person,
        &json!({ "op": "rename", "thread": "t-none", "title": "x" }),
    )
    .unwrap();
    let refused = read_until(&mut person, |f| f.get("reply").is_some());
    assert_eq!(refused["reply"], "thread-refused", "{refused}");
    assert_eq!(refused["thread"], "t-none");
    assert_eq!(refused["code"], "no-thread");
}

#[test]
fn claude_signed_in_by_a_token_in_the_keyring_is_reported_signed_in() {
    use crowbar_lever::keyring::{Keyring, MemoryKeyring};
    use crowbar_lever::probe::{InstanceProber, SystemInstanceProber};
    use crowbar_lever::settings::builtin_claude_code;
    use crowbar_protocol::lever::{HarnessInstanceConfig, InstanceState};
    use std::sync::Arc;

    let dir = TempDir::new();
    let script = common::write_script(&dir.0, &json!({ "default_steps": [] }));
    for (n, var) in ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_AUTH_TOKEN"]
        .into_iter()
        .enumerate()
    {
        let id = format!("claude-token-{n}");
        // Empty config_dir simulates Claude Code before a keyring token is injected into the probe env.
        let config_dir = dir.0.join(&id);
        std::fs::create_dir_all(&config_dir).unwrap();
        let instance = HarnessInstanceConfig {
            id: id.clone(),
            enabled: true,
            program: stub_claude_bin().to_string(),
            args: vec!["--script".into(), script.to_str().unwrap().into()],
            config_dir: Some(config_dir.to_str().unwrap().into()),
            sensitive_env: vec![var.to_string()],
            ..builtin_claude_code()
        };
        let keyring = MemoryKeyring::unlocked();
        let prober = SystemInstanceProber::new(Arc::clone(&keyring) as Arc<dyn Keyring>);

        let unset = prober.probe(&instance);
        assert_eq!(unset.state, InstanceState::NotSignedIn, "{var} not yet in the keyring");

        keyring.seed(&id, var, "token-never-logged");
        let full = prober.probe(&instance);
        assert_eq!(full.state, InstanceState::SignedIn, "{var} in the keyring: {full:?}");
        assert_eq!(full.sensitive_env_set, vec![var.to_string()]);
    }
}

fn stub_claude_children(lever_pid: u32) -> Vec<u32> {
    std::fs::read_to_string(format!("/proc/{lever_pid}/task/{lever_pid}/children"))
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .filter(|pid: &u32| {
            matches!(
                std::fs::read(format!("/proc/{pid}/cmdline")),
                Ok(raw) if String::from_utf8_lossy(&raw).contains("crowbar-stub-claude")
            )
        })
        .collect()
}

#[test]
fn a_claude_turn_after_a_project_move_waits_for_the_lingering_process_and_holds_back_no_peer() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script_path = common::write_script(
        &dir.0,
        &json!({
            "linger_after_close": true,
            "rules": [
                { "contains": "again", "steps": [{ "step": "text", "text": "Again" }] },
                {
                    "contains": "make_it",
                    "steps": [
                        {
                            "step": "call_mcp",
                            "id": "tu_mcp_proj",
                            "server": "crowbar",
                            "tool": "make_project",
                            "arguments": { "name": "demo", "place": workdir },
                            "ask": true
                        },
                        scheduled::wakeup(scheduled::later()),
                        scheduled::cron("a1234567",scheduled::later()),
                        { "step": "text", "text": "Made" }
                    ]
                }
            ]
        }),
    );
    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script_path,
            None,
            Some(&cfg_dir)
        )]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &[
            "--settings".into(),
            settings.to_str().unwrap().into(),
            "--fulcrum-wayland-socket".into(),
            fulcrum.socket.to_str().unwrap().into(),
        ],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");

    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "make_it", &workdir);
    let req = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": thread, "request": req["request"], "answer": "once" }),
    )
    .unwrap();
    let ev = turn_events(&mut person, &thread, turn);
    assert_eq!(ev.last().unwrap()["event"], "done", "{ev:?}");
    assert_eq!(
        call(&mut person, json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
    let old = stub_claude_children(lever.pid());
    assert_eq!(old.len(), 1, "{old:?}");
    let old = old[0];

    let (_, turn) = send_to(&mut person, Some(&thread), None, "again", &workdir);
    let mut other = handshake(&lever.person);
    write_frame(&mut other, &json!({ "op": "status" })).unwrap();
    read_until(&mut other, |f| f.get("reply").is_some());
    assert!(common::alive(old), "the status came after the old process had gone");

    common::wait_until("the thread's next process starts", || {
        let processes = stub_claude_children(lever.pid());
        assert!(
            processes.len() <= 1,
            "two processes of one thread ran at once: {processes:?}"
        );
        processes.iter().any(|&pid| pid != old)
    });
    assert!(!common::alive(old));
    let ev = turn_events(&mut person, &thread, turn);
    assert_eq!(ev.last().unwrap()["event"], "done", "{ev:?}");
    assert_eq!(text_of(&ev), "Again");
}

fn call(peer: &mut UnixStream, request: Value) -> Value {
    write_frame(peer, &request).unwrap();
    read_until(peer, |v| v.get("reply").is_some())
}

fn delegate_parent(dir: &Path) -> (RunningLever, UnixStream, String) {
    scripted_parent(dir, json!([]))
}

fn sandbox_parent(dir: &Path) -> (RunningLever, UnixStream, String) {
    let (lever, mut peer) = configured_parent_in(dir, json!({"version":"2.1.353"}), &dir.join("account"), &[], &[]);
    let cwd = dir.join("work");
    std::fs::create_dir(&cwd).unwrap();
    let parent = start_delegate_parent(&mut peer, &cwd);
    (lever, peer, parent)
}

#[test]
#[ignore = "requires Bubblewrap user namespaces, socat and ripgrep"]
fn claude_limited_delegate_command_isolation_is_checked_before_every_message() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = sandbox_parent(&dir.0);
    let choices = call(&mut peer, json!({"op":"delegate-targets","thread":parent}));
    assert_eq!(
        choices["targets"][0]["read_only"]["access"],
        json!(["files-only", "commands-with-scratch"])
    );
    let receipt = give_with_access(&mut peer, &parent, "command", "commands-with-scratch");
    let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["state"], "done", "{task}");
    assert_eq!(task["task"]["access"], "commands-with-scratch");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let cfg = dir.0.join("account");
    let log = cfg.join("log");
    let launch = live_log_entries(&log)
        .into_iter()
        .find(|v| v["event"] == "spawn" && v["argv"].as_array().unwrap().contains(&json!("Read,Glob,Grep,Bash")))
        .unwrap();
    assert_eq!(launch["cwd"], json!(dir.0.join("work")));
    assert_eq!(launch["strict_mcp_config"], true);
    assert_eq!(launch["has_crowbar_mcp_auth_env"], false);
    common::write_script(
        &cfg,
        &json!({"version":"2.1.353","limited_controls":{"sandbox_enabled":false}}),
    );
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Withhold follow-up"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(turn_events(&mut peer, child, 2).last().unwrap()["event"], "failed");
    assert!(!live_log_entries(&log).iter().any(|v| v["text"] == "Withhold follow-up"));
}

#[test]
#[ignore = "requires Bubblewrap, socat and ripgrep for command discovery"]
fn claude_limited_delegate_command_isolation_keeps_a_narrower_assignment_on_reuse() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = sandbox_parent(&dir.0);
    let choices = call(&mut peer, json!({"op":"delegate-targets","thread":parent}));
    assert_eq!(
        choices["targets"][0]["read_only"]["access"],
        json!(["files-only", "commands-with-scratch"])
    );
    let first = call(
        &mut peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"narrow","assignments":[
            {"instance":"claude-code","model":"sonnet","effort":"high","access":"files-only","brief":"Read fixture"}]}),
    );
    assert_eq!(first["reply"], "delegated", "{first}");
    let ended = |peer: &mut UnixStream| read_until(peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    let task = ended(&mut peer);
    assert_eq!(task["task"]["state"], "done", "{task}");
    assert_eq!(task["task"]["access"], "files-only");
    turn_events(&mut peer, &parent, 2);
    let mut request = json!({"op":"delegate","thread":parent,"turn":1,"key":"again","assignments":[
        {"instance":"claude-code","model":"sonnet","effort":"high",
         "brief":"Withhold command request","continue_child":first["tasks"][0]["child"],"access":"commands"}]});
    let refused = call(&mut peer, request.clone());
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("can only read"));
    request["assignments"][0].as_object_mut().unwrap().remove("access");
    request["assignments"][0]["brief"] = json!("Read again");
    let accepted = call(&mut peer, request);
    assert_eq!(accepted["tasks"][0]["child"], first["tasks"][0]["child"], "{accepted}");
    let task = ended(&mut peer);
    assert_eq!(task["task"]["state"], "done", "{task}");
    assert_eq!(task["task"]["access"], "files-only");
    let log = live_log_entries(&dir.0.join("account/log"));
    assert!(!log.iter().any(|v| v["text"] == "Withhold command request"));
    let limited: Vec<_> = log
        .iter()
        .filter(|v| v["event"] == "spawn" && v["argv"].as_array().unwrap().contains(&json!("--restricted")))
        .collect();
    assert_eq!(limited.len(), 2);
    assert!(
        limited
            .iter()
            .all(|v| v["argv"].as_array().unwrap().contains(&json!("Read,Glob,Grep")))
    );
}

#[test]
#[ignore = "requires Bubblewrap user namespaces, socat and ripgrep"]
fn claude_limited_delegate_command_isolation_refuses_missing_or_contradictory_evidence() {
    for mut script in [
        json!({"limited_controls":{"sandbox_enabled":null}}),
        json!({"limited_controls":{"sandbox_enabled":false}}),
        json!({"limited_controls":{"get_settings":{"effective":{"disableAllHooks":true}}}}),
        json!({"limited_init":{"tools":["Read","Glob","Grep"]}}),
        json!({"limited_init":{"tools":["Read","Glob","Grep","Bash","Agent"]}}),
        json!({"limited_init":{"sandbox_enabled":false}}),
    ] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent) = sandbox_parent(&dir.0);
        script["version"] = json!("2.1.353");
        let cfg = dir.0.join("account");
        common::write_script(&cfg, &script);
        give_with_access(&mut peer, &parent, "bad", "commands-with-scratch");
        let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
        assert_eq!(task["task"]["state"], "failed", "{script} {task}");
        let reason = task["task"]["error"].as_str().unwrap();
        assert!(reason.contains("isolation") || reason.contains("tools"), "{reason}");
        assert!(
            !live_log_entries(&cfg.join("log"))
                .iter()
                .any(|v| v["text"] == "Review fixture")
        );
    }
}

fn scripted_parent(dir: &Path, rules: Value) -> (RunningLever, UnixStream, String) {
    parent_with_script(dir, json!({"version":"2.1.345","rules":rules}))
}

fn configured_parent(dir: &Path, config: Value) -> (RunningLever, UnixStream) {
    configured_parent_with_args(dir, config, &[])
}

fn configured_parent_with_args(dir: &Path, config: Value, extra: &[String]) -> (RunningLever, UnixStream) {
    configured_parent_in(dir, config, dir, extra, &[])
}

fn configured_parent_in(
    dir: &Path,
    config: Value,
    fixture: &Path,
    extra: &[String],
    env: &[(&str, &str)],
) -> (RunningLever, UnixStream) {
    let cfg = dir.join("account");
    write_stub_account(&cfg, "person@example.org");
    let script = common::write_script(fixture, &config);
    let mut instance = claude_instance_json("claude-code", "Claude Code", &script, None, Some(&cfg));
    instance["args"] = json!([]);
    instance["env"] = json!({"STUB_CLAUDE_SCRIPT":script, "STUB_CLAUDE_LOG":fixture.join("log")});
    let settings = write_claude_settings(dir, json!([instance]));
    let mut args = vec!["--settings".into(), settings.display().to_string()];
    if config["ignore_interrupt"] == true {
        args.extend(["--stop-timeout-ms".into(), "300".into()]);
    }
    args.extend_from_slice(extra);
    let lever = RunningLever::start_raw(dir, my_uid(), my_uid(), &args, env);
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "claude-code", "signed-in");
    (lever, peer)
}

fn parent_with_script(dir: &Path, config: Value) -> (RunningLever, UnixStream, String) {
    let (lever, mut peer) = configured_parent(dir, config);
    let cwd = dir.join("work");
    std::fs::create_dir(&cwd).unwrap();
    let parent = start_delegate_parent(&mut peer, &cwd);
    (lever, peer, parent)
}

fn start_delegate_parent(peer: &mut UnixStream, cwd: &Path) -> String {
    let sent = call(
        peer,
        json!({"op":"send","instance":"claude-code","mode":"full-access","cwd":cwd,"text":"Parent only"}),
    );
    let parent = sent["thread"].as_str().unwrap();
    assert_eq!(turn_events(peer, parent, 1).last().unwrap()["event"], "done");
    assert_eq!(resume(peer, parent)["mode"], "full-access");
    call(peer, json!({"op":"models","instance":"claude-code"}));
    parent.into()
}

fn give_limited(peer: &mut UnixStream, parent: &str, key: &str) -> Value {
    give_with_access(peer, parent, key, "files-only")
}

fn give_with_access(peer: &mut UnixStream, parent: &str, key: &str, access: &str) -> Value {
    let receipt = call(
        peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":key,"assignments":[
            {"instance":"claude-code","model":"sonnet","effort":"high","brief":"Review fixture","access":access}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    receipt
}

#[test]
fn claude_side_works_in_its_parents_mode_without_a_restricted_session() {
    for mode in ["ask-first", "full-access"] {
        let dir = TempDir::new();
        let (lever, mut peer) = configured_parent(&dir.0, json!({"version":"2.1.345","rules":[]}));
        common::check_side_access(&lever, &mut peer, "claude-code", "sonnet", mode);
        assert!(
            !live_log_entries(&dir.0.join("log"))
                .into_iter()
                .any(|e| e["event"] == "spawn" && e["argv"].as_array().unwrap().contains(&json!("--restricted")))
        );
        let told = live_log_entries(&dir.0.join("account/instructions.jsonl"));
        assert_eq!(told.len(), 2);
        for entry in told {
            assert!(
                entry["text"].as_str().unwrap().ends_with(common::SIDE_INSTRUCTIONS),
                "{entry}"
            );
        }
    }
}

#[test]
fn claude_suggests_a_message_for_the_person_and_for_a_delegate_only_after_it_becomes_independent() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let suggestions = || {
        live_log_entries(&dir.0.join("account/instructions.jsonl"))
            .into_iter()
            .map(|entry| entry["promptSuggestions"].as_bool().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(suggestions(), [true]);
    let receipt = give_with_access(&mut peer, &parent, "work", "parent");
    let task = &receipt["tasks"][0];
    let child = task["child"].as_str().unwrap();
    let ended = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(ended["task"]["state"], "done", "{ended}");
    turn_events(&mut peer, &parent, 2);
    assert_eq!(suggestions(), [true, false]);
    let promoted = call(&mut peer, json!({"op":"promote","thread":child,"task":task["task"]}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    drop(peer);
    drop(lever);
    let (_lever, mut peer) = configured_parent(&dir.0, json!({"version":"2.1.345","rules":[]}));
    let (_, turn) = send_to(&mut peer, Some(child), None, "Continue here", &dir.0.join("work"));
    assert_eq!(turn_events(&mut peer, child, turn).last().unwrap()["event"], "done");
    assert_eq!(suggestions(), [true, false, true]);
}

#[test]
fn claude_reassignment_keeps_the_childs_conversation() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let first = give_limited(&mut peer, &parent, "first");
    let ended = |peer: &mut UnixStream| read_until(peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(ended(&mut peer)["task"]["state"], "done");
    turn_events(&mut peer, &parent, 2);
    let receipt = call(
        &mut peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"again","assignments":[
            {"instance":"claude-code","model":"sonnet","effort":"high",
             "brief":"Check the count","continue_child":first["tasks"][0]["child"]}]}),
    );
    assert_eq!(receipt["tasks"][0]["child"], first["tasks"][0]["child"], "{receipt}");
    let result = ended(&mut peer);
    assert_eq!(result["task"]["state"], "done", "{result}");
    assert_eq!(result["task"]["child"]["turn"], 2);
    let child = resume(&mut peer, first["tasks"][0]["child"].as_str().unwrap());
    assert_eq!(child["turns"][1]["answer"], "Stub reply (prior=1): Check the count");
    let log = live_log_entries(&dir.0.join("log"));
    let guides: Vec<_> = log
        .iter()
        .filter(|entry| entry["event"] == "review" && !entry["guide"].is_null())
        .map(|entry| (entry["text"].as_str().unwrap(), entry["guide"].as_str().unwrap()))
        .collect();
    assert_eq!(guides.len(), 2, "{log:?}");
    for ((text, guide), brief) in guides.iter().zip(["Review fixture", "Check the count"]) {
        assert_eq!(*text, brief);
        assert!(guide.contains("You can’t run commands or change anything."), "{guide}");
        assert!(
            guide.contains("You can’t give work to other threads from this read-only session."),
            "{guide}"
        );
    }
    let targets = call(
        &mut peer,
        json!({"op":"delegate-targets","thread":first["tasks"][0]["child"]}),
    );
    assert_eq!(targets["code"], "refused", "{targets}");
}

#[test]
fn claude_limited_delegate_discloses_file_only_access_and_refuses_required_commands() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let choices = call(&mut peer, json!({"op":"delegate-targets","thread":parent}));
    assert_eq!(choices["capacity"]["available"], 3);
    let target = &choices["targets"][0];
    assert_eq!(target["status"], "available", "{choices}");
    assert_eq!(target["read_only"]["status"], "available", "{choices}");
    assert_eq!(target["read_only"]["access"], json!(["files-only"]), "{choices}");
    let mut request = json!({"op":"delegate","thread":parent,"turn":1,"key":"require","assignments":[
        {"instance":"claude-code","model":"sonnet","effort":"high","access":"commands","brief":"Review fixture"}]});
    for tool in ["commands", "commands-with-scratch"] {
        request["assignments"][0]["access"] = json!(tool);
        let reply = call(&mut peer, request.clone());
        assert_eq!(reply["code"], "refused", "{reply}");
        assert!(reply["message"].as_str().unwrap().contains("commands"));
    }
    assert!(
        !live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|v| v["text"] == "Review fixture")
    );
    request["assignments"][0]["access"] = json!("files-only");
    let accepted = call(&mut peer, request.clone());
    assert_eq!(accepted["reply"], "delegated", "{accepted}");
    let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["access"], "files-only");
    assert_eq!(task["task"]["state"], "done");
    assert_eq!(call(&mut peer, request.clone()), accepted);
    request["assignments"][0]["access"] = json!("commands");
    assert_eq!(call(&mut peer, request)["code"], "invalid-request");
}

#[test]
fn claude_limited_delegate_verifies_the_session_and_rechecks_before_a_followup() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = give_limited(&mut peer, &parent, "check");
    let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["state"], "done", "{task}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let record = resume(&mut peer, child);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["turns"][0]["answer"], "Stub reply (prior=0): Review fixture");
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Follow up"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(
        text_of(&turn_events(&mut peer, child, 2)),
        "Stub reply (prior=1): Follow up"
    );
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","limited_init":{"tools":["Read","Glob","Grep","Agent"]}}),
    );
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Withhold this"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(turn_events(&mut peer, child, 3).last().unwrap()["event"], "failed");
    let log = live_log_entries(&dir.0.join("log"));
    assert!(!json!(log).to_string().contains("Withhold this"));
    let launches: Vec<_> = log
        .iter()
        .filter(|e| e["event"] == "spawn" && e["argv"].as_array().unwrap().contains(&json!("--restricted")))
        .collect();
    assert_eq!(launches.len(), 3);
    for launch in launches {
        assert_eq!(launch["cwd"], json!(dir.0.join("work")));
        assert_eq!(launch["strict_mcp_config"], true);
        let args = launch["argv"].as_array().unwrap();
        for required in [
            "--safe-mode",
            "--disable-slash-commands",
            "Read,Glob,Grep",
            "--permission-mode=dontAsk",
            "--model=sonnet",
            "--effort=high",
        ] {
            assert!(args.contains(&json!(required)), "{args:?}");
        }
        assert!(!launch["argv"].to_string().contains("skip-permissions"));
    }
}

#[test]
fn claude_limited_delegate_withholds_the_brief_when_any_check_fails() {
    for mut script in [
        json!({"version":"2.1.337"}),
        json!({"limited_init":{"subtype":"status"}}),
        json!({"limited_check_turns":1}),
        json!({"limited_check_message":{"type":"assistant","message":{"model":"claude-sonnet-4-6","content":[{"type":"text","text":"Unexpected"}]}}}),
        json!({"limited_check_message":{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"tool_use"}]}}}),
        json!({"limited_check_message":{"type":"stream_event"}}),
        json!({"limited_check_message":{"type":"system","subtype":"task_progress"}}),
        json!({"limited_check_message":{"type":"system","subtype":"task_updated"}}),
        json!({"limited_check_message":{"type":"system","subtype":"task_notification"}}),
        json!({"limited_init":{"skills":["custom"]}}),
        json!({"limited_init":{"slash_commands":["custom"]}}),
        json!({"limited_init":{"plugins":[{"path":"custom"}]}}),
        json!({"limited_init":{"session_id":"wrong"}}),
        json!({"limited_init":{"cwd":"/"}}),
        json!({"limited_init":{"additional_directories":["/"]}}),
        json!({"limited_init":{"model":"other"}}),
        json!({"limited_init":{"permissionMode":"bypassPermissions"}}),
        json!({"limited_init":{"tools":null}}),
        json!({"limited_init":{"tools":["Read","Glob","Grep","Write"]}}),
        json!({"limited_init":{"tools":["Read","Glob","Grep","mcp__fixture__ping"]}}),
        json!({"limited_controls":{"list_permission_rules":{}}}),
        json!({"limited_controls":{"get_hooks_listing":{"hooks":[{}]}}}),
        json!({"limited_controls":{"mcp_status":{"mcpServers":[{"name":"fixture"}]}}}),
        json!({"limited_controls":{"get_settings":{"effective":{"disableAllHooks":true},"applied":{"model":"claude-sonnet-4-6","effort":"low","advisor":null,"ultracode":false}}}}),
    ] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent) = delegate_parent(&dir.0);
        if script["version"].is_null() {
            script["version"] = json!("2.1.345");
        }
        common::write_script(&dir.0, &script);
        give_limited(&mut peer, &parent, "bad");
        let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
        assert_eq!(task["task"]["state"], "failed", "{script} {task}");
        let reason = task["task"]["error"].as_str().unwrap();
        assert!(reason.len() <= 160 && !reason.contains("Review fixture"));
        if script["limited_init"]["tools"].is_array() {
            assert!(reason.contains("tools"), "{reason}");
        }
        let history = resume(&mut peer, &parent);
        assert_eq!(history["turns"][0]["tasks"][0]["error"], reason);
        assert!(
            !live_log_entries(&dir.0.join("log"))
                .iter()
                .any(|v| v["text"] == "Review fixture"),
            "{script}"
        );
    }
}

#[test]
fn claude_limited_delegate_rechecks_folder_and_policy_after_the_tool_check() {
    for change in ["policy", "missing", "replaced", "registered"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        let hold = dir.0.join("account/hold");
        std::fs::write(&hold, "").unwrap();
        give_limited(&mut peer, &parent, "hold");
        let log = dir.0.join("log");
        common::wait_until("local tool check", || {
            live_log_entries(&log).iter().any(|v| v["text"] == "/cost")
        });
        let work = dir.0.join("work");
        if change == "replaced" {
            std::fs::rename(&work, dir.0.join("previous")).unwrap();
            std::fs::create_dir(&work).unwrap();
        } else if change == "missing" {
            std::fs::remove_dir(work).unwrap();
        } else if change == "registered" {
            let mut drawer = handshake(&lever.surface);
            let saved = call(&mut drawer, json!({"op":"open-project","path":work}));
            assert_eq!(saved["reply"], "project-saved", "{saved}");
        } else {
            let changed = call(
                &mut peer,
                json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["claude-code"]}}),
            );
            assert_eq!(changed["reply"], "ok", "{changed}");
        }
        std::fs::remove_file(hold).unwrap();
        let task = read_until(&mut watcher, |v| v["event"] == "task" && v["task"]["ended"].is_number());
        assert_eq!(task["task"]["state"], "failed", "{task}");
        assert!(!live_log_entries(&log).iter().any(|v| v["text"] == "Review fixture"));
    }
}

#[test]
fn claude_limited_delegate_rechecks_the_working_subfolder_before_sending_a_persons_follow_up() {
    for replaced in [false, true] {
        let dir = TempDir::new();
        let (lever, mut peer) = configured_parent(&dir.0, json!({"version":"2.1.345","rules":[]}));
        let mut drawer = handshake(&lever.surface);
        let book = dir.0.join("book");
        let work = book.join("Chapter");
        std::fs::create_dir_all(&work).unwrap();
        let saved = call(&mut drawer, json!({"op":"open-project","path":book}));
        assert_eq!(saved["reply"], "project-saved", "{saved}");
        let parent = start_delegate_parent(&mut peer, &work);
        let receipt = give_limited(&mut peer, &parent, "chapter");
        let child = receipt["tasks"][0]["child"].as_str().unwrap();
        let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
        assert_eq!(task["task"]["state"], "done", "{task}");
        turn_events(&mut peer, &parent, 2);
        let hold = dir.0.join("account/hold");
        std::fs::write(&hold, "").unwrap();
        let recheck =
            json!({"op":"recheck","thread":child,"task":receipt["tasks"][0]["task"],"text":"Check the ending"});
        let sent = call(&mut drawer, recheck);
        assert_eq!(sent["turn"], 2, "{sent}");
        let log = dir.0.join("log");
        common::wait_until("the second review checks its tools", || {
            live_log_entries(&log).iter().filter(|v| v["text"] == "/cost").count() == 2
        });
        if replaced {
            std::fs::rename(&work, dir.0.join("previous")).unwrap();
            std::fs::create_dir(work).unwrap();
        }
        std::fs::remove_file(hold).unwrap();
        let events = turn_events(&mut drawer, child, 2);
        assert_eq!(
            events.last().unwrap()["event"],
            if replaced { "failed" } else { "done" },
            "{events:?}"
        );
        let delivered = live_log_entries(&log)
            .into_iter()
            .filter(|v| v["text"] == "Check the ending")
            .count();
        assert_eq!(delivered, usize::from(!replaced));
    }
}

#[test]
fn claude_limited_delegate_denies_permission_updates_and_stop_reaches_the_child() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","rules":[{"contains":"Review fixture","steps":[
            {"step":"tool_call","id":"attempt","tool":"Write","input":{"file_path":"fixture"},"suggestions":[{"type":"setMode","mode":"bypassPermissions"}]},
            {"step":"sleep_ms","ms":30000}
        ]}]}),
    );
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = give_limited(&mut peer, &parent, "stop");
    let log = dir.0.join("log");
    common::wait_until("denied permission", || {
        live_log_entries(&log).iter().any(|v| {
            v["event"] == "permission"
                && v["answer"]["behavior"] == "deny"
                && v["answer"]["updatedPermissions"].is_null()
        })
    });
    let queued = call(
        &mut peer,
        json!({"op":"send","thread":receipt["tasks"][0]["child"],"text":"Wait for verification"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let stop = call(&mut peer, json!({"op":"stop","thread":receipt["tasks"][0]["child"]}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    let task = read_until(&mut watcher, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["state"], "stopped", "{task}");
}

#[test]
fn claude_limited_delegate_stop_during_verification_ends_the_process_without_a_brief() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    std::fs::write(dir.0.join("account/hold"), "").unwrap();
    let receipt = give_limited(&mut peer, &parent, "opening");
    let log = dir.0.join("log");
    common::wait_until("local tool check", || {
        live_log_entries(&log).iter().any(|v| v["text"] == "/cost")
    });
    let pid = limited_pid(&log);
    let stop = call(&mut peer, json!({"op":"stop","thread":receipt["tasks"][0]["child"]}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    let task = read_until(&mut watcher, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["state"], "stopped", "{task}");
    common::wait_until("stopped verification process", || !common::alive(pid));
    assert!(!live_log_entries(&log).iter().any(|v| v["text"] == "Review fixture"));
}

fn limited_pid(log: &Path) -> u32 {
    let entry = live_log_entries(log)
        .into_iter()
        .find(|v| v["text"] == "/cost")
        .unwrap();
    serde_json::from_value(entry["pid"].clone()).unwrap()
}

#[test]
fn claude_limited_delegate_ends_the_process_if_access_widens_or_other_work_starts() {
    for (step, reason, message) in [
        (
            json!({"step":"permission_mode","mode":"bypassPermissions"}),
            "left its read-only mode",
            "system status",
        ),
        (
            json!({"step":"subagent","task_id":"helper","tool_use_id":"call","description":"helper","prompt":"read","steps":[]}),
            "started a helper",
            "system task_started",
        ),
        (
            json!({"step":"emit","message":{"type":"system","subtype":"background_tasks_changed","tasks":[
                {"task_id":"command","task_type":"local_bash","description":"probe"}]}}),
            "moved a command to the background",
            "system background_tasks_changed",
        ),
    ] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        common::write_script(
            &dir.0,
            &json!({"version":"2.1.345","rules":[{"contains":"Review fixture","steps":[step,{"step":"sleep_ms","ms":30000}]}]}),
        );
        give_limited(&mut peer, &parent, "changed");
        let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
        assert_eq!(task["task"]["state"], "failed", "{step} {task}");
        assert!(task["task"]["error"].as_str().unwrap().contains(reason), "{task}");
        let logged = format!("was stopped: it did not keep to its read-only session: {message}");
        common::wait_until("the log to name the message", || lever.log_text().contains(&logged));
        let pid = limited_pid(&dir.0.join("log"));
        common::wait_until("failed review process to exit", || !common::alive(pid));
    }
}

#[test]
fn claude_limited_delegate_cannot_restart_a_missing_session_for_a_followup() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = give_limited(&mut peer, &parent, "missing");
    let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["state"], "done", "{task}");
    let log = dir.0.join("log");
    let entries = live_log_entries(&log);
    let brief = entries.iter().find(|v| v["text"] == "Review fixture").unwrap();
    let sid = brief["session_id"].as_str().unwrap();
    let file = transcripts(&dir.0.join("account"))
        .into_iter()
        .find(|p| p.file_stem().is_some_and(|s| s == sid))
        .unwrap();
    std::fs::remove_file(file).unwrap();
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Withhold this"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(turn_events(&mut peer, child, 2).last().unwrap()["event"], "failed");
    let entries = live_log_entries(&log);
    assert!(entries.iter().any(|v| v["resumed"] == true && v["session_id"] == sid));
    assert!(!entries.iter().any(|v| v["text"] == "Withhold this"));
    assert_eq!(entries.iter().filter(|v| v["text"] == "/cost").count(), 1);
}

#[test]
fn claude_limited_delegate_resumes_after_temporary_replacement_with_opencode_during_verification() {
    let dir = TempDir::new();
    let cfg = dir.0.join("account");
    write_stub_account(&cfg, "person@example.org");
    let script = common::write_script(&dir.0, &json!({"version":"2.1.345"}));
    let log = dir.0.join("log");
    let mut instance = claude_instance_json("work", "Claude Code", &script, None, Some(&cfg));
    instance["args"] = json!([]);
    instance["env"] = json!({"STUB_CLAUDE_SCRIPT":script, "STUB_CLAUDE_LOG":log});
    let (lever, mut peer, parent) = crate::codex::delegate_parent_with_instances(&dir.0, vec![instance]);
    wait_for_instance_state(&mut peer, "work", "signed-in");
    call(&mut peer, json!({"op":"models","instance":"work","cwd":"/tmp"}));
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(
        &mut peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"swap","assignments":[
            {"instance":"work","model":"sonnet","effort":"high","brief":"Review fixture","access":"files-only"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let task = read_until(&mut watcher, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["state"], "done", "{task}");
    let hold = cfg.join("hold");
    std::fs::write(&hold, "").unwrap();
    resume(&mut watcher, child);
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Withhold this"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    common::wait_until("local tool check", || {
        live_log_entries(&log).iter().filter(|v| v["text"] == "/cost").count() == 2
    });
    let path = dir.0.join("settings.json");
    let original = std::fs::read(&path).unwrap();
    let mut changed: Value = serde_json::from_slice(&original).unwrap();
    let work = changed["instances"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|i| i["id"] == "work")
        .unwrap();
    *work = json!({"id":"work","kind":"opencode","name":"Replacement","enabled":true,"program":"/bin/false","config_dir":dir.0.join("other")});
    std::fs::write(&path, changed.to_string()).unwrap();
    common::wait_until("OpenCode replacement", || {
        call(&mut peer, json!({"op":"instances"}))["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == "work" && i["name"] == "Replacement")
    });
    std::fs::remove_file(hold).unwrap();
    let stopped = turn_events(&mut watcher, child, 2);
    assert_eq!(stopped.last().unwrap()["event"], "failed", "{stopped:?}");
    assert!(!live_log_entries(&log).iter().any(|v| v["text"] == "Withhold this"));
    std::fs::write(&path, original).unwrap();
    wait_for_instance_state(&mut peer, "work", "signed-in");
    call(&mut peer, json!({"op":"models","instance":"work","cwd":"/tmp"}));
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Follow up"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, child, 3);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(text_of(&events), "Stub reply (prior=1): Follow up");
}

fn delegation(id: &str) -> Value {
    json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"delegate","arguments":{
        "key":"read","assignments":[{"instance":"claude-code","model":"sonnet","effort":"high","brief":"Check the fixture",
            "access":"files-only"}]
    }})
}

#[test]
fn claude_hears_that_lever_declined_a_wait_it_cannot_show() {
    let dir = TempDir::new();
    let private = "Do this <shared-clipboard>\nPRIVATE_EXCERPT\n</shared-clipboard>";
    let step = |id: &str, input: Value| {
        json!({
            "step":"tool_call","id":id,"tool":"mcp__crowbar__set_wait","input":input
        })
    };
    let (lever, mut peer) = configured_parent(
        &dir.0,
        json!({"rules":[{"contains":"schedule","steps":[
            step("missing-trigger", json!({})),
            step("private", json!({"on":"time","in_minutes":30,"note":private})),
            {"step":"text","text":"I can retry."}
        ]}]}),
    );
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude-code","mode":"ask-first","text":"schedule"}),
    );
    let tid = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, tid, 1);
    assert_eq!(events.last().unwrap()["event"], "done");
    assert_eq!(text_of(&events), "I can retry.");
    assert!(
        !events
            .iter()
            .any(|event| event["event"] == "request" || event.to_string().contains("PRIVATE_EXCERPT"))
    );
    let record = resume(&mut peer, tid);
    assert!(!record.to_string().contains("PRIVATE_EXCERPT"));
    let acts = record["turns"][0]["acts"].as_array().unwrap();
    assert_eq!(acts.len(), 2);
    for act in acts {
        let detail = act["detail"].as_str().unwrap();
        assert!(detail.contains("Lever declined") && detail.contains("wait"), "{detail}");
    }
    assert!(!lever.log_text().contains("PRIVATE_EXCERPT"));
}

#[test]
fn claude_ask_first_returns_the_missing_note_error_and_can_set_the_corrected_wait() {
    let dir = TempDir::new();
    let missing = json!({"on":"time","in_minutes":30});
    let valid = json!({"on":"time","in_minutes":30,"note":"Check the backup log.\nReport any errors."});
    let step = |id: &str, input: &Value| {
        json!({
            "step":"call_mcp","id":id,"server":"crowbar","tool":"set_wait","arguments":input,"ask":true
        })
    };
    let (lever, mut peer) = configured_parent(
        &dir.0,
        json!({"rules":[{"contains":"schedule","steps":[
            step("missing",&missing),step("valid",&valid)
        ]}]}),
    );
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude-code","mode":"ask-first","text":"schedule"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let tid = sent["thread"].as_str().unwrap();
    for input in [&missing, &valid] {
        let request = read_until(&mut peer, |v| {
            (v["event"] == "request" && v["state"] == "waiting")
                || matches!(v["event"].as_str(), Some("done" | "stopped" | "failed"))
        });
        assert_eq!(request["title"], "crowbar_set_wait", "{request}");
        assert_eq!(
            serde_json::from_str::<Value>(request["detail"].as_str().unwrap()).unwrap(),
            *input
        );
        write_frame(
            &mut peer,
            &json!({"op":"answer","thread":tid,"request":request["request"],"answer":"once"}),
        )
        .unwrap();
    }
    assert_eq!(turn_events(&mut peer, tid, 1).last().unwrap()["event"], "done");
    let record = resume(&mut peer, tid);
    let acts = &record["turns"][0]["acts"];
    assert!(
        acts[0]["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("Add 'note' saying what to do")),
        "{acts}"
    );
    let waits = call(&mut peer, json!({"op":"waits"}));
    assert_eq!(waits["waits"].as_array().unwrap().len(), 1);
    assert_eq!(waits["waits"][0]["note"], valid["note"]);
    let results: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["allowed"], v["ok"]]))
        .collect();
    assert_eq!(json!(results), json!([["missing", true, false], ["valid", true, true]]));
    assert!(!lever.log_text().contains("Check the backup log."));
}

#[test]
fn claude_private_requests_distinguish_the_native_helper_and_parent_with_the_same_retry_key() {
    let dir = TempDir::new();
    let prompt = |id: &str| {
        json!({
            "step":"call_mcp","id":id,"server":"crowbar","tool":"request_secret",
            "arguments":{"label":"Service login","reason":"Connect to the service","clientRequestId":"same"}
        })
    };
    let rules = json!([{"contains":"Sign in twice","steps":[
        {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
            prompt("worker-call"),{"step":"text","text":"Native reply"}
        ]},
        prompt("main-call"),{"step":"text","text":"Parent reply"}
    ]}]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut person = handshake(&lever.person);
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Sign in twice", &dir.0.join("work"));
    for native in [true, false] {
        let event = read_until(&mut peer, |v| {
            (v["event"] == "request" && v["state"] == "waiting")
                || matches!(v["event"].as_str(), Some("failed" | "done"))
        });
        assert_eq!(event["kind"], "request_secret", "{event}");
        assert_eq!(event["subagent"].is_string(), native, "{event}");
        let declined = call(
            &mut person,
            json!({"op":"answer-secret","thread":parent,"request":event["request"],"values":null}),
        );
        assert_eq!(declined["reply"], "ok", "{declined}");
    }
    assert_eq!(turn_events(&mut peer, &parent, turn).last().unwrap()["event"], "done");
}

#[test]
fn claude_lets_only_the_parent_ask_for_a_thread_and_reads_the_one_the_person_chose() {
    let dir = TempDir::new();
    let step = |id: &str, tool: &str, arguments: Value| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":tool,"arguments":arguments});
    let ask = |id: &str| {
        step(
            id,
            "request_thread",
            json!({"reason":"Review the draft","search":"draft"}),
        )
    };
    let (lever, mut peer, other) = scripted_parent(&dir.0, json!([]));
    let mut person = handshake(&lever.person);
    let read = |id: &str| step(id, "read_thread", json!({"thread_id":other}));
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","rules":[{"contains":"Review the other thread","steps":[
            {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
                ask("worker-call"),{"step":"text","text":"Native reply"}
            ]},
            read("before"),ask("main-call"),read("after"),{"step":"text","text":"Parent reply"}
        ]}]}),
    );
    let elsewhere = dir.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let (parent, turn) = send_to(
        &mut peer,
        None,
        Some("claude-code"),
        "Review the other thread",
        &elsewhere,
    );
    let event = read_until(&mut peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting") || matches!(v["event"].as_str(), Some("failed" | "done"))
    });
    assert_eq!(event["kind"], "request_thread", "{event}");
    assert!(event["subagent"].is_null(), "{event}");
    assert!(!event.to_string().contains("Parent only"), "{event}");
    let allowed = call(
        &mut person,
        json!({"op":"answer","thread":parent,"request":event["request"],"answer":"once","responses":{"thread":other}}),
    );
    assert_eq!(allowed["reply"], "ok", "{allowed}");
    assert_eq!(turn_events(&mut peer, &parent, turn).last().unwrap()["event"], "done");
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([
            ["worker-call", false],
            ["before", false],
            ["main-call", true],
            ["after", true]
        ])
    );
}

#[test]
fn claude_suggests_a_note_from_its_parent_alone_and_a_fresh_thread_finds_it_with_full_access() {
    let dir = TempDir::new();
    let step = |id: &str, tool: &str, arguments: Value| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":tool,"arguments":arguments});
    let keep = |id: &str| step(id, "keep_note", json!({"kind":"decision","text":"Use SQLite."}));
    let find = |id: &str| step(id, "find_notes", json!({"search":"sqlite"}));
    let work = dir.0.join("work");
    std::fs::create_dir(&work).unwrap();
    let (lever, mut peer) = configured_parent(
        &dir.0,
        json!({"version":"2.1.345","rules":[
            {"contains":"Remember the format","steps":[
                {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
                    keep("worker-keep"),find("worker-find"),{"step":"text","text":"Native reply"}
                ]},
                keep("main-keep"),{"step":"text","text":"Kept"}
            ]},
            {"contains":"Which format","steps":[find("fresh-find"),{"step":"text","text":"Found"}]}
        ]}),
    );
    let mut person = handshake(&lever.person);
    let opened = call(&mut person, json!({"op":"open-project","path":work}));
    let project = opened["project"].clone();
    let mut send = |text: &str| {
        let sent = call(
            &mut peer,
            json!({"op":"send","project":project,"cwd":work,"instance":"claude-code","mode":"full-access","text":text}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        sent["thread"].as_str().unwrap().to_owned()
    };
    let first = send("Remember the format");
    let mut watcher = handshake(&lever.surface);
    resume(&mut watcher, &first);
    let waiting = |v: &Value| v["event"] == "request" && v["state"] == "waiting";
    let request = {
        let record = call(&mut person, json!({"op":"resume","thread":first}));
        let known = record["turns"][0]["requests"][0].clone();
        if known.is_null() {
            read_until(&mut watcher, waiting)
        } else {
            known
        }
    };
    assert_eq!(request["kind"], "keep_note", "{request}");
    assert!(request["subagent"].is_null(), "{request}");
    let source = format!("crowbar-thread://{first}#turn-1");
    assert_eq!(
        request["note"],
        json!({"kind":"decision","text":"Use SQLite.","source":source})
    );
    let kept = call(
        &mut person,
        json!({"op":"answer","thread":first,"request":request["request"],"answer":"once"}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let done = |thread: &str, person: &mut UnixStream| {
        common::wait_until("the turn to end", || {
            call(person, json!({"op":"resume","thread":thread}))["turns"][0]["state"] == "done"
        });
    };
    done(&first, &mut person);
    let fresh = send("Which format");
    done(&fresh, &mut person);
    let entries = live_log_entries(&dir.0.join("log"));
    let calls: Vec<_> = entries
        .iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([
            ["worker-keep", false],
            ["worker-find", true],
            ["main-keep", true],
            ["fresh-find", true]
        ])
    );
    assert!(entries.iter().any(|v| v["event"] == "spawn"));
    assert!(!json!(entries).to_string().contains("SQLite"));
    let notes = call(&mut person, json!({"op":"project-notes","project":project}));
    let forgotten = call(
        &mut person,
        json!({"op":"forget-note","project":project,"note":notes["notes"][0]["note"],"expected_revision":1}),
    );
    assert_eq!(forgotten["reply"], "note-forgotten", "{forgotten}");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let mut tables = db.prepare("SELECT name FROM sqlite_master WHERE type='table'").unwrap();
    let tables: Vec<String> = tables
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(tables.contains(&"acts".to_owned()));
    for table in tables {
        let mut rows = db.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let columns = rows.column_count();
        let mut rows = rows.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for column in 0..columns {
                let value = format!("{:?}", row.get_ref(column).unwrap().as_str());
                assert!(!value.contains("SQLite"), "{table}: {value}");
            }
        }
    }
}

#[test]
fn claude_doing_work_for_a_parent_suggests_a_note_from_its_main_agent_alone() {
    let dir = TempDir::new();
    let step = |id: &str, tool: &str, arguments: Value| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":tool,"arguments":arguments});
    let keep = |id: &str| {
        step(
            id,
            "keep_note",
            json!({"kind":"fact","text":"The count starts at one."}),
        )
    };
    let find = |id: &str| step(id, "find_notes", json!({}));
    let mut work = delegation("give");
    let assignment = &mut work["arguments"]["assignments"][0];
    assignment.as_object_mut().unwrap().remove("access");
    assignment["brief"] = json!("Fix the count");
    let (lever, mut peer) = configured_parent(
        &dir.0,
        json!({"version":"2.1.345","rules":[
            {"contains":"Fix the count","steps":[
                {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
                    keep("worker-keep"),find("worker-find"),{"step":"text","text":"Native reply"}
                ]},
                find("child-find"),keep("child-keep"),{"step":"text","text":"Fixed"}
            ]},
            {"contains":"Give the work","steps":[work,{"step":"text","text":"Given"}]}
        ]}),
    );
    let book = dir.0.join("work");
    std::fs::create_dir(&book).unwrap();
    let mut person = handshake(&lever.person);
    let project = call(&mut person, json!({"op":"open-project","path":book}))["project"].clone();
    let parent = start_delegate_parent(&mut peer, &book);
    send_to(&mut peer, Some(&parent), None, "Give the work", &book);
    let mut tasks = Value::Null;
    common::wait_until("the child to wait for the person", || {
        tasks = call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
        tasks["waiting"] == true
    });
    let child = tasks["child"]["thread"].clone();
    let record = call(&mut person, json!({"op":"resume","thread":child}));
    let requests = record["turns"][0]["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1, "{record}");
    assert_eq!(requests[0]["kind"], "keep_note");
    assert!(requests[0]["subagent"].is_null(), "{record}");
    let kept = call(
        &mut person,
        json!({"op":"answer","thread":child,"request":requests[0]["request"],"answer":"once"}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    common::wait_until("the work to end", || {
        call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"][0]["state"] == "done"
    });
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp" && v["id"] != "give")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([
            ["worker-keep", false],
            ["worker-find", true],
            ["child-find", true],
            ["child-keep", true]
        ])
    );
    let notes = call(&mut person, json!({"op":"project-notes","project":project}));
    assert_eq!(notes["notes"].as_array().unwrap().len(), 1, "{notes}");
}

#[test]
fn claude_launches_from_an_observed_main_call_and_rejects_the_native_helpers_call() {
    let dir = TempDir::new();
    let launch = |id: &str| {
        json!({
            "step":"call_mcp","id":id,"server":"crowbar","tool":"launch_thread",
            "arguments":{"plain_talk":true,"title":"Independent","message":"Check the ending",
                "instance":"claude-code","model":"sonnet","mode":"ask-first","request_id":id}
        })
    };
    let rules = json!([{"contains":"Start independent work","steps":[
        {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
            launch("worker-launch"),{"step":"text","text":"Native reply"}
        ]},
        launch("main-launch"),{"step":"text","text":"Parent reply"}
    ]}]);
    std::fs::create_dir_all(dir.0.join("lever-home")).unwrap();
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let (_, turn) = send_to(
        &mut peer,
        Some(&parent),
        None,
        "Start independent work",
        &dir.0.join("work"),
    );
    let events = turn_events(&mut peer, &parent, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([["worker-launch", false], ["main-launch", true]]),
        "{events:?}"
    );
    let mut person = handshake(&lever.person);
    let listed = call(&mut person, json!({"op":"list"}));
    let rows = listed["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{listed}");
    let launched = rows.iter().find(|row| row["thread"] != parent).unwrap();
    let id = launched["thread"].as_str().unwrap();
    common::wait_until("the launched Claude Code session", || {
        resume(&mut person, id)["turns"][0]["state"] != "working"
    });
    let record = resume(&mut person, id);
    assert_eq!(record["turns"][0]["state"], "done", "{record}");
    assert_eq!(record["turns"][0]["message"], "Check the ending");
    assert_eq!(record["turns"][0]["origin"], "launch");
    let source = rows.iter().find(|row| row["thread"] == parent).unwrap();
    assert_eq!(
        record["turns"][0]["sender"],
        json!({"thread":parent,"turn":turn,"title":source["title"]})
    );
    assert_eq!(record["mode"], "ask-first");
    assert!(!record.to_string().contains("Parent only"));
}

#[test]
fn claude_launches_require_the_live_caller_to_still_be_in_its_recorded_folder() {
    let dir = TempDir::new();
    let rules = json!([{"contains":"Start another thread","steps":[
        {"step":"call_mcp","id":"launch","server":"crowbar","tool":"launch_thread",
         "arguments":{"plain_talk":true,"instance":"claude-code","model":"sonnet","mode":"ask-first"}},
        {"step":"text","text":"Parent reply"}
    ]}]);
    std::fs::create_dir_all(dir.0.join("lever-home")).unwrap();
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let work = dir.0.join("work");
    std::fs::rename(&work, dir.0.join("original")).unwrap();
    std::fs::create_dir(&work).unwrap();
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Start another thread", &work);
    let events = turn_events(&mut peer, &parent, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp" && v["id"] == "launch")
        .map(|v| v["ok"].clone())
        .collect();
    assert_eq!(calls, [false]);
    let mut person = handshake(&lever.person);
    let listed = call(&mut person, json!({"op":"list"}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
}

#[test]
fn claude_launches_in_auto_ask_only_for_more_access_and_plan_cannot_launch() {
    for (mode, target) in [
        ("ask-first", "ask-first"),
        ("accept-edits", "ask-first"),
        ("auto", "ask-first"),
        ("auto", "full-access"),
        ("plan", "ask-first"),
    ] {
        let automatic = mode == "auto" && target == "ask-first";
        let dir = TempDir::new();
        let rules = json!([{"contains":"Start another thread","steps":[
            {"step":"call_mcp","id":"launch","server":"crowbar","tool":"launch_thread",
             "arguments":{"plain_talk":true,"message":"Check the ending","instance":"claude-code",
                 "model":"sonnet","effort":"high","mode":target}},
            {"step":"text","text":"Parent reply"}
        ]}]);
        std::fs::create_dir_all(dir.0.join("lever-home")).unwrap();
        let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
        let mut person = handshake(&lever.person);
        let changed = call(&mut peer, json!({"op":"set-mode","thread":parent,"mode":mode}));
        assert_eq!(changed["reply"], "mode-set", "{mode}: {changed}");
        let (_, turn) = send_to(
            &mut peer,
            Some(&parent),
            None,
            "Start another thread",
            &dir.0.join("work"),
        );
        let event = read_until(&mut peer, |v| {
            matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
        });
        if mode == "plan" || automatic {
            assert_eq!(event["event"], "done", "{event}");
        } else {
            assert_eq!(event["title"], "Start an independent thread?", "{mode}: {event}");
            let detail = event["detail"].as_str().unwrap();
            for text in [
                "No project",
                "Claude Code",
                "sonnet",
                "high",
                target,
                "Check the ending",
            ] {
                assert!(detail.contains(text), "{mode}: {detail}");
            }
            let declined = call(
                &mut person,
                json!({"op":"answer","thread":parent,"request":event["request"],"answer":"no"}),
            );
            assert_eq!(declined["reply"], "ok", "{declined}");
            assert_eq!(turn_events(&mut peer, &parent, turn).last().unwrap()["event"], "done");
        }
        let entries = live_log_entries(&dir.0.join("log"));
        let result = entries
            .iter()
            .find(|v| v["event"] == "mcp" && v["id"] == "launch")
            .unwrap();
        assert_eq!(result["ok"], automatic, "{mode}: {result}");
        assert_eq!(
            call(&mut person, json!({"op":"list"}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            1 + usize::from(automatic)
        );
    }
}

#[test]
fn claude_parent_alone_can_submit_and_cancel_on_its_own_turn() {
    let dir = TempDir::new();
    let cancel = |id: &str| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"cancel_task","arguments":{"task":"receipt"}});
    let mut main = delegation("main");
    main["ask"] = json!(true);
    let rules = json!([
        {"contains":"Choose a reviewer","steps":[
            {"step":"text","text":"Waiting"},
            {"step":"await_steer","timeout_ms":5000},
            {"step":"call_mcp","id":"choices","server":"crowbar","tool":"delegate_targets","arguments":{},"ask":true},
            {"step":"subagent","task_id":"native","tool_use_id":"launch","description":"Check","prompt":"Help","steps":[
                {"step":"call_mcp","id":"worker-ask","server":"crowbar","tool":"delegate_targets","arguments":{},"ask":true},
                delegation("worker"),{"step":"text","text":"Native reply"}
            ]},
            main,
            {"step":"subagent","task_id":"other","tool_use_id":"launch2","description":"Check","prompt":"Help","steps":[cancel("worker-stop")]},
            {"step":"call_mcp","id":"read","server":"crowbar","tool":"task_result","arguments":{"task":"receipt"}},
            cancel("main-stop"),
            {"step":"text","text":"Parent reply"}
        ]},
        {"contains":"Check the fixture","steps":[{"step":"sleep_ms","ms":10000}]}
    ]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut steerer = handshake(&lever.person);
    let (_, n) = send_to(&mut peer, Some(&parent), None, "Choose a reviewer", &dir.0.join("work"));
    read_until(&mut peer, |v| v["event"] == "text");
    steer(&mut steerer, &parent, "Review the fixture");
    let events = turn_events(&mut peer, &parent, n);
    assert!(
        events.iter().any(|e| e.to_string().contains("Native reply")),
        "{events:?}"
    );
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["allowed"], v["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([
            ["choices", true, true],
            ["worker-ask", false, false],
            ["worker", true, false],
            ["main", true, true],
            ["worker-stop", true, false],
            ["read", true, true],
            ["main-stop", true, true]
        ])
    );
    assert_eq!(turn_events(&mut peer, &parent, n + 1).last().unwrap()["event"], "done");
    let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(tasks["tasks"][0]["state"], "stopped", "{tasks}");
}

#[test]
fn claude_parent_stop_retires_confirmation_and_rejects_a_repeated_call_id() {
    let dir = TempDir::new();
    let rules = json!([{"contains":"Try a review","steps":[delegation("attempt")]}]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut person = handshake(&lever.person);
    let saved = call(
        &mut person,
        json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}}),
    );
    assert_eq!(saved["reply"], "ok", "{saved}");
    let send = |p: &mut UnixStream| send_to(p, Some(&parent), None, "Try a review", &dir.0.join("work")).1;
    let n = send(&mut peer);
    let event = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
    });
    assert_eq!(event["state"], "waiting", "{event}");
    assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
    let late = call(
        &mut person,
        json!({"op":"answer","thread":parent,"request":event["request"],"answer":"once"}),
    );
    assert_eq!(late["reply"], "error", "{late}");
    turn_events(&mut peer, &parent, n);
    let next = send(&mut peer);
    let end = read_until(&mut peer, |v| {
        v["turn"] == next && matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
    });
    assert_eq!(end["event"], "done", "{end}");
    let tasks = call(&mut person, json!({"op":"tasks","thread":parent}));
    assert_eq!(tasks["tasks"], json!([]));
}

#[test]
fn claude_parent_refusal_retires_the_call_before_a_tool_result() {
    for (answer, allowed) in [("no", false), ("once", true)] {
        let dir = TempDir::new();
        let stop = json!({"step":"call_mcp","id":"ask","server":"crowbar","tool":"cancel_task",
            "arguments":{"task":"receipt"},"ask":true,"ignore_denial":true});
        let rules = json!([
            {"contains":"Request a review","steps":[delegation("give"), stop]},
            {"contains":"Check the fixture","steps":[{"step":"sleep_ms","ms":10000}]}
        ]);
        let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
        let mut person = handshake(&lever.person);
        let (_, n) = send_to(&mut peer, Some(&parent), None, "Request a review", &dir.0.join("work"));
        let ask = read_until(&mut peer, |v| {
            matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
        });
        assert_eq!(ask["title"], "crowbar_cancel_task", "{ask}");
        let reply = call(
            &mut person,
            json!({"op":"answer","thread":parent,"request":ask["request"],"answer":answer}),
        );
        assert_eq!(reply["reply"], "ok", "{reply}");
        turn_events(&mut peer, &parent, n);
        let entries = live_log_entries(&dir.0.join("log"));
        let result = entries
            .iter()
            .find(|v| v["event"] == "mcp" && v["id"] == "ask")
            .unwrap();
        assert_eq!(result["ok"], allowed);
        let mut state = Value::Null;
        common::wait_until("the task to settle", || {
            state = call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"][0]["state"].clone();
            !allowed || state == "stopped"
        });
        assert_eq!(state == "stopped", allowed, "{state}");
    }
}

#[test]
fn claude_parent_cannot_use_an_ordinary_permission_to_authorize_a_task() {
    let dir = TempDir::new();
    let mut give = delegation("collision");
    give["ask"] = json!(true);
    give["ask_as"] = json!("Bash");
    give["ignore_denial"] = json!(true);
    let rules = json!([{"contains":"Attempt a review","steps":[give]}]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut person = handshake(&lever.person);
    let (_, n) = send_to(&mut peer, Some(&parent), None, "Attempt a review", &dir.0.join("work"));
    let event = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
    });
    if event["event"] == "request" {
        let answer = call(
            &mut person,
            json!({"op":"answer","thread":parent,"request":event["request"],"answer":"once"}),
        );
        assert_eq!(answer["reply"], "ok", "{answer}");
        turn_events(&mut peer, &parent, n);
    }
    let tasks = call(&mut person, json!({"op":"tasks","thread":parent}));
    assert_eq!(tasks["tasks"], json!([]));
    assert_eq!(event["event"], "done", "{event}");
}

#[test]
fn claude_parent_rejects_the_stopped_prompt_after_a_forced_restart() {
    check_stopped_prompt(None);
}

#[test]
fn claude_parent_rejects_a_prompt_reported_between_stop_and_forced_restart() {
    check_stopped_prompt(Some(2));
}

fn check_stopped_prompt(hold_submit_on_turn: Option<u64>) {
    let dir = TempDir::new();
    let targets =
        |id: &str| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"delegate_targets","arguments":{}});
    let (lever, mut peer, parent) = parent_with_script(
        &dir.0,
        json!({
            "version":"2.1.345","ignore_interrupt":true,
            "prompt_ids":["setup","stopped","stopped","fresh"],
            "hold_submit_on_turn":hold_submit_on_turn,
            "rules":[
                {"contains":"Hold open","steps":[{"step":"text","text":"Waiting"},{"step":"sleep_ms","ms":30000}]},
                {"contains":"Replay","steps":[targets("replay")]},
                {"contains":"Fresh","steps":[targets("fresh")]}
            ]
        }),
    );
    let send = |stream: &mut UnixStream, text: &str| send_to(stream, Some(&parent), None, text, &dir.0.join("work")).1;
    let turn = send(&mut peer, "Hold open");
    assert_eq!(turn, 2);
    if hold_submit_on_turn.is_some() {
        common::wait_until("command started before its prompt callback", || {
            live_log_entries(&dir.0.join("log"))
                .iter()
                .any(|v| v["event"] == "holding_submit")
        });
    } else {
        read_until(&mut peer, |v| v["event"] == "text");
    }
    let mut person = handshake(&lever.person);
    assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
    assert_eq!(
        turn_events(&mut peer, &parent, turn).last().unwrap()["event"],
        "stopped"
    );
    for text in ["Replay", "Fresh"] {
        let turn = send(&mut peer, text);
        assert_eq!(turn_events(&mut peer, &parent, turn).last().unwrap()["event"], "done");
    }
    let log = live_log_entries(&dir.0.join("log"));
    assert!(log.iter().any(|v| v["event"] == "spawn" && v["resumed"] == true));
    let calls: Vec<_> = log
        .iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(json!(calls), json!([["replay", false], ["fresh", true]]));
}

#[test]
fn claude_parent_listing_before_initialization_waits_for_the_cli_version() {
    for (version, available) in [("2.1.344", false), ("2.1.345", true)] {
        let dir = TempDir::new();
        let (_lever, mut peer) = configured_parent(&dir.0, json!({"version":version}));
        let hold = dir.0.join("account/hold-init");
        std::fs::write(&hold, "").unwrap();
        let (parent, turn) = send_to(&mut peer, None, Some("claude-code"), "Initialize", &dir.0);
        let mut path = None;
        common::wait_until("main session configuration", || {
            path = live_log_entries(&dir.0.join("log"))
                .into_iter()
                .find(|v| v["event"] == "spawn" && v["no_session_persistence"] == false)
                .and_then(|v| v["mcp_config_path"].as_str().map(str::to_owned));
            path.is_some()
        });
        let config: Value = serde_json::from_slice(&std::fs::read(path.unwrap()).unwrap()).unwrap();
        let env = &config["mcpServers"]["crowbar"]["env"];
        let socket = Path::new(env["CROWBAR_MCP_SOCKET"].as_str().unwrap());
        let mut bridge = handshake(socket);
        let request = json!({"op":"mcp-list-tools","auth":env["CROWBAR_MCP_AUTH"]});
        write_frame(&mut bridge, &request).unwrap();
        bridge.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        assert!(read_frame(&mut bridge).is_err());
        assert_eq!(call(&mut peer, json!({"op":"instances"}))["reply"], "instances");
        std::fs::remove_file(&hold).unwrap();
        bridge.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let response = read_frame(&mut bridge).unwrap();
        let tools = response["tools"].as_array().unwrap();
        for name in [
            "delegate_targets",
            "delegate",
            "cancel_task",
            "task_result",
            "launch_thread",
            "send_thread",
            "stop_thread",
        ] {
            assert_eq!(tools.iter().any(|t| t["name"] == name), available, "{version} {name}");
        }
        assert_eq!(turn_events(&mut peer, &parent, turn).last().unwrap()["event"], "done");
    }
}

#[test]
fn claude_session_has_all_its_tools_when_lever_inherits_a_setting_to_wait_for_them() {
    let dir = TempDir::new();
    let (_lever, mut peer) = configured_parent_in(
        &dir.0,
        json!({"version":"2.1.345","lists_tools":true}),
        &dir.0,
        &[],
        &[("MCP_CONNECTION_NONBLOCKING", "0")],
    );
    let (parent, turn) = send_to(&mut peer, None, Some("claude-code"), "Start", &dir.0);
    assert_eq!(turn_events(&mut peer, &parent, turn).last().unwrap()["event"], "done");
    let log = live_log_entries(&dir.0.join("log"));
    let listed: Vec<_> = log.iter().filter(|v| v["event"] == "tools").collect();
    assert_eq!(listed.len(), 1, "{log:?}");
    let names = listed[0]["names"].as_array().unwrap();
    assert!(names.contains(&json!("delegate")), "{names:?}");
}

#[test]
fn claude_surface_compact_on_resume_precedes_the_first_desktop_snapshot() {
    let dir = TempDir::new();
    let cfg = dir.0.join("claude-cfg");
    write_stub_account(&cfg, "person@example.org");
    let script = common::write_script(&dir.0, &json!({}));
    let settings = write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script,
            None,
            Some(&cfg)
        )]),
    );
    let mut args = vec!["--settings".into(), settings.display().to_string()];
    let thread = {
        let lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &args, &[]);
        let mut person = handshake(&lever.person);
        wait_for_instance_state(&mut person, "claude-code", "signed-in");
        let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "first", &dir.0);
        assert_eq!(turn_events(&mut person, &thread, turn).last().unwrap()["event"], "done");
        thread
    };
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    args.extend(["--fulcrum-wayland-socket".into(), fulcrum.socket.display().to_string()]);
    let lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &args, &[]);
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");
    let mut surface = handshake(&lever.surface);
    fulcrum.wait_manager_told();
    let (_, turn) = send_to(&mut surface, Some(&thread), None, "/compact", &dir.0);
    let events = turn_events(&mut surface, &thread, turn);
    assert_eq!(text_of(&events), "Stub reply (prior=1): /compact");
    let (_, turn) = send_to(&mut surface, Some(&thread), None, "continue", &dir.0);
    let _events = turn_events(&mut surface, &thread, turn);
}

#[test]
fn claude_promotion_keeps_the_verified_session_and_checks_a_followup_after_the_parent_stops() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = give_limited(&mut peer, &parent, "keep");
    let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(task["task"]["state"], "done");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let promoted = call(
        &mut peer,
        json!({"op":"promote","thread":child,"task":receipt["tasks"][0]["task"]}),
    );
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    let send = |peer: &mut UnixStream, text: &str| call(peer, json!({"op":"send","thread":child,"text":text}));
    assert_eq!(send(&mut peer, "Follow up")["reply"], "sent");
    assert_eq!(
        text_of(&turn_events(&mut peer, child, 2)),
        "Stub reply (prior=1): Follow up"
    );
    common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","limited_init":{"tools":["Read","Write"]}}),
    );
    assert_eq!(send(&mut peer, "Withheld")["reply"], "sent");
    assert_eq!(turn_events(&mut peer, child, 3).last().unwrap()["event"], "failed");
    assert!(
        !json!(live_log_entries(&dir.0.join("log")))
            .to_string()
            .contains("Withheld")
    );
}

#[test]
fn claude_pictures_reach_the_drawer_and_a_crowbar_capture_does_not() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let file = workdir.join("shot.png");
    let picture = |width, color| {
        let (png, data) = common::plain_png(width, 48, color);
        let block = json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":data}});
        (png, block)
    };
    let (png, opened) = picture(320, [40, 90, 160]);
    std::fs::write(&file, png).unwrap();
    let (_, returned) = picture(64, [200, 10, 10]);
    let (_, captured) = picture(96, [10, 200, 10]);
    let script_path = common::write_script(
        &dir.0,
        &json!({"rules":[{"contains":"look","steps":[
            {"step":"tool_call","id":"tu_1","tool":"Read","input":{"file_path":file},"ask":false,
                "content":[opened]},
            {"step":"tool_call","id":"tu_2","tool":"mcp__pics__snap","ask":false,
                "content":[{"type":"text","text":"here"},returned]},
            {"step":"tool_call","id":"tu_3","tool":"mcp__crowbar__click","ask":false,"content":[captured]},
            {"step":"text","text":"Seen."}
        ]}]}),
    );
    let instance = claude_instance_json(
        "claude-code",
        "Claude Code",
        &script_path,
        Some(&log_path),
        Some(&cfg_dir),
    );
    let settings = write_claude_settings(&dir.0, json!([instance]));
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "look", &workdir);
    let events = turn_events(&mut person, &thread, turn);
    assert_eq!(text_of(&events), "Seen.");
    common::assert_pictures(&lever, &thread, &[(Some("shot.png"), 320, 48), (None, 64, 48)]);
}

#[test]
fn a_claude_picture_lever_cannot_read_leaves_the_row_and_the_turn_alone() {
    let dir = TempDir::new();
    let workdir = dir.0.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let cfg_dir = dir.0.join("claude-cfg");
    write_stub_account(&cfg_dir, "person@example.org");
    let log_path = dir.0.join("stub.log");
    let picture =
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"UNREADABLE-PICTURE"}});
    let script_path = common::write_script(
        &dir.0,
        &json!({"rules":[{"contains":"look","steps":[
            {"step":"tool_call","id":"tu_1","tool":"Read","input":{"file_path":"/tmp/gone.png"},"ask":false,
                "content":[picture]},
            {"step":"tool_call","id":"tu_2","tool":"mcp__pics__snap","ask":false,
                "content":[{"type":"text","text":"here"},picture]},
            {"step":"text","text":"Seen."}
        ]}]}),
    );
    let instance = claude_instance_json(
        "claude-code",
        "Claude Code",
        &script_path,
        Some(&log_path),
        Some(&cfg_dir),
    );
    let settings = write_claude_settings(&dir.0, json!([instance]));
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "look", &workdir);
    let events = turn_events(&mut person, &thread, turn);
    assert_eq!(text_of(&events), "Seen.");
    let record = resume(&mut person, &thread);
    let acts = record["turns"][0]["acts"].as_array().unwrap();
    let rows: Vec<_> = acts
        .iter()
        .map(|act| [&act["title"], &act["state"], &act["detail"]])
        .collect();
    assert_eq!(
        rows,
        [
            [&json!("/tmp/gone.png"), &json!("done"), &Value::Null],
            [&json!("mcp_pics_snap"), &json!("done"), &json!("here")]
        ],
        "{record}"
    );
    assert!(!json!([events, record]).to_string().contains("UNREADABLE-PICTURE"));
}

#[test]
fn claude_automatic_calls_keep_ordinary_reads_without_using_a_search_or_a_chosen_thread() {
    let dir = TempDir::new();
    let step = |id: &str, tool: &str, arguments: Value| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":tool,"arguments":arguments});
    let mut steps = vec![
        step("chosen", "request_thread", json!({"reason":"Review the draft"})),
        step("search", "list_threads", json!({"search":"ochre"})),
    ];
    let mut expected = vec![json!(["chosen", true]), json!(["search", true])];
    for (source, marker) in [
        ("origin", json!({"kind":"task-notification"})),
        ("wakeup_source", json!("schedule_wakeup")),
    ] {
        for (label, tool, arguments, allowed) in [
            ("self", "read_thread", json!({"thread_id":null}), true),
            ("local", "read_thread", json!({"thread_id":"t-book"}), true),
            ("elsewhere", "read_thread", json!({"thread_id":"t-atlas"}), false),
            ("find", "list_threads", json!({"search":"ochre"}), false),
        ] {
            let id = format!("{source}-{label}");
            let mut call = step(&id, tool, arguments);
            call[source] = marker.clone();
            steps.push(call);
            expected.push(json!([id, allowed]));
        }
    }
    steps.push(step("verified", "read_thread", json!({"thread_id":"t-atlas"})));
    expected.push(json!(["verified", true]));
    steps.push(json!({"step":"text","text":"Done."}));
    let config = json!({"version":"2.1.345","rules":[{"contains":"Read notes","steps":steps}]});
    let (lever, mut peer) = configured_parent(&dir.0, config);
    common::search_target(&lever);
    let work = dir.0.join("Book");
    std::fs::create_dir(&work).unwrap();
    let project = call(&mut peer, json!({"op":"open-project","path":work}));
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "INSERT INTO threads(id,harness_name,mode,project_id,project_state,title,cwd,created_at,updated_at,needs_history,harness_instance)
         VALUES('t-book','Fixture','ask-first',?1,'chosen','Local notes',?2,1,1,0,'fixture')",
        [project["project"].as_str().unwrap(),work.to_str().unwrap()],
    ).unwrap();
    db.execute(
        "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('t-book',1,'What was the title?','The canal.','done',1,1)",
        [],
    )
    .unwrap();
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude-code","cwd":work,"project":project["project"],
        "mode":"full-access","text":"Read notes"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let event = read_until(&mut peer, |v| v["event"] == "request" || v["event"] == "done");
    assert_eq!(event["kind"], "request_thread", "{event}");
    let answer = call(
        &mut handshake(&lever.person),
        json!({"op":"answer","thread":thread,"request":event["request"],
        "answer":"once","responses":{"thread":"t-atlas"}}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    assert_eq!(turn_events(&mut peer, thread, 1).last().unwrap()["event"], "done");
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(calls, expected);
}

#[test]
fn claude_search_across_projects_binds_the_read_to_a_main_tool_use() {
    for mode in ["full-access", "ask-first", "auto"] {
        search_with_claude(mode);
    }
}

fn search_with_claude(mode: &str) {
    let dir = TempDir::new();
    let step = |id: &str, tool: &str, arguments: Value| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":tool,"arguments":arguments});
    let search = |id: &str| step(id, "list_threads", json!({"search":"ochre"}));
    let read = |id: &str| step(id, "read_thread", json!({"thread_id":"t-atlas"}));
    let config = json!({"version":"2.1.345","rules":[{"contains":"Check the other project","steps":[
        read("before"),search("search"),
        {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
            search("worker-search"),read("worker-read"),{"step":"text","text":"Native reply"}
        ]},
        read("read"),{"step":"text","text":"Parent reply"}
    ]}]});
    let (lever, mut peer) = configured_parent(&dir.0, config);
    common::search_target(&lever);
    let work = dir.0.join("Book");
    std::fs::create_dir(&work).unwrap();
    let project = call(&mut peer, json!({"op":"open-project","path":work}));
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude-code","cwd":work,"project":project["project"],
        "mode":mode,"text":"Check the other project"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    if mode != "full-access" {
        common::allow_search(&mut peer, &mut handshake(&lever.person), thread);
    }
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([
            ["before", false],
            ["search", true],
            ["worker-search", false],
            ["worker-read", false],
            ["read", true]
        ])
    );
    let saved = resume(&mut peer, thread);
    assert_eq!(
        saved["turns"][0]["requests"].as_array().unwrap().last().unwrap()["choice"]["chosen"]["thread_id"],
        "t-atlas"
    );
}

#[test]
fn claude_private_steer_is_unconfirmed_on_exit() {
    unconfirmed_private_steer(true);
}

#[test]
fn claude_private_steer_is_unconfirmed_when_cancellation_is_not_confirmed() {
    unconfirmed_private_steer(false);
}

fn unconfirmed_private_steer(exit: bool) {
    use std::os::unix::fs::DirBuilderExt;

    let dir = TempDir::new();
    let runtime = TempDir(Path::new("/dev/shm").join(dir.0.file_name().unwrap()));
    std::fs::DirBuilder::new().mode(0o700).create(&runtime.0).unwrap();
    let finish = if exit {
        json!({"step":"exit_mid_turn"})
    } else {
        json!({"step":"text","text":"Finishing."})
    };
    let config = json!({"version":"2.1.345", "rules":[{"contains":"Pair the tablet","steps":[
        {"step":"call_mcp","id":"pair","server":"crowbar","tool":"request_secret",
         "arguments":{"label":"Pairing code","reason":"Connect the tablet","timeoutMs":25}},
        {"step":"text","text":"Waiting for input."},
        {"step":"await_steer","acknowledge":false,"timeout_ms":15000},finish
    ]}]});
    let (lever, mut peer) = configured_parent_in(
        &dir.0,
        config,
        &dir.0,
        &[],
        &[("XDG_RUNTIME_DIR", runtime.0.to_str().unwrap())],
    );
    let mut person = handshake(&lever.person);
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude-code","mode":"ask-first","text":"Pair the tablet"}),
    );
    assert_eq!(sent["reply"], "sent");
    let thread = sent["thread"].as_str().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let card = read_until(&mut peer, |v| {
        v["event"] == "request" || matches!(v["event"].as_str(), Some("done" | "failed"))
    });
    assert_eq!(card["kind"], "request_secret");
    let ready = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("text" | "done" | "failed"))
    });
    assert_eq!(ready["event"], "text");
    let sample = "example-tablet-code";
    let answer = call(
        &mut person,
        json!({"op":"answer-secret", "thread":thread, "request":card["request"],
        "values":{"secret":sample}}),
    );
    assert_eq!(answer["reply"], "ok");
    let mut history = Value::Null;
    common::wait_until("the private steer to settle", || {
        history = resume(&mut person, thread);
        let outcome = &history["turns"][0]["requests"][0]["answer"];
        history["turns"].as_array().unwrap().len() > 1
            || !matches!(outcome.as_str(), Some("submitted" | "delivering") | None)
    });
    assert_eq!(history["turns"][0]["requests"][0]["answer"], "uncertain");
    assert_eq!(history["turns"].as_array().unwrap().len(), 1);
    let log = live_log_entries(&dir.0.join("log"));
    assert_eq!(log.iter().filter(|entry| entry["event"] == "steer_queued").count(), 1);
    if !exit {
        assert!(
            log.iter()
                .any(|entry| entry["event"] == "cancel_async_message" && entry["cancelled"] == false)
        );
    }
    let files = runtime.0.join("crowbar-lever/secrets").join(thread);
    assert!(std::fs::read_dir(files).unwrap().next().is_none());
    let messages = format!("{} {}", history, lever.log_text());
    assert!(!messages.contains(sample) && !messages.contains("crowbar-lever/secrets/"));
}

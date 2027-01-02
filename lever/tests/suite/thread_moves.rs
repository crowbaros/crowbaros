//! End-to-end integration tests for moving threads between harness instances
//! (GitHub issue #634).

mod project_access;

use crate::common;

use common::fake_fulcrum::{FakeFulcrum, FakeWindow};
use common::*;
use crowbar_lever::settings::SETTINGS_VERSION;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn write_atomic(path: &Path, body: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

fn write_named_script(dir: &Path, name: &str, body: &Value) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, serde_json::to_string_pretty(body).unwrap()).unwrap();
    path
}

fn read_reply(peer: &mut UnixStream) -> Value {
    read_until(peer, |frame| frame.get("reply").is_some())
}

fn wait_for_instances(peer: &mut UnixStream, mut pred: impl FnMut(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        write_frame(peer, &json!({ "op": "instances" })).unwrap();
        let reply = read_reply(peer);
        assert_eq!(reply["reply"], "instances", "{reply}");
        if pred(&reply) {
            return reply;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for instances state: {reply}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn rpc_methods(path: &Path) -> Vec<String> {
    live_log_entries(path)
        .into_iter()
        .filter_map(|v| v.get("method").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn rpc_loads(path: &Path) -> Vec<String> {
    session_ids(&live_log_entries(path), "session/load")
}

fn rpc_deletes(path: &Path) -> Vec<String> {
    session_ids(&live_log_entries(path), "session/delete")
}

fn start_with_settings(dir: &Path, settings: &Value, extra_args: &[String]) -> (PathBuf, RunningLever) {
    let settings_path = dir.join("lever.json");
    write_atomic(&settings_path, &serde_json::to_vec_pretty(settings).unwrap());
    let mut extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    extra.extend(extra_args.iter().cloned());
    let lever = RunningLever::start_raw(dir, my_uid(), my_uid(), &extra, &[]);
    (settings_path, lever)
}

fn send_req(peer: &mut UnixStream, req: &Value) -> (String, u64) {
    write_frame(peer, req).unwrap();
    let reply = read_reply(peer);
    assert_eq!(reply["reply"], "sent", "{reply}");
    (
        reply["thread"].as_str().unwrap().to_string(),
        reply["turn"].as_u64().unwrap(),
    )
}

fn set_model_req(peer: &mut UnixStream, thread: &str, instance: Option<&str>, model: &str) -> Value {
    let mut body = json!({ "op": "set-model", "thread": thread, "model": model });
    if let Some(inst) = instance {
        body["instance"] = json!(inst);
    }
    write_frame(peer, &body).unwrap();
    read_reply(peer)
}

fn acp_instance(id: &str, name: &str, script: &Path, log: Option<&Path>) -> Value {
    let mut args = vec!["--script".to_string(), script.to_str().unwrap().to_string()];
    if let Some(log) = log {
        args.push("--log".to_string());
        args.push(log.to_str().unwrap().to_string());
    }
    json!({
        "id": id,
        "kind": "acp",
        "name": name,
        "accent": "#5d87a8",
        "enabled": true,
        "program": stub_bin(),
        "args": args,
    })
}

fn opencode_instance(
    id: &str,
    name: &str,
    config_dir: &Path,
    script: &Path,
    log: Option<&Path>,
    env_out: Option<&Path>,
    extra_env: Value,
) -> Value {
    let auth_path = config_dir.join("data/opencode/auth.json");
    write_atomic(&auth_path, br#"{"stub":{"type":"oauth","access":"ok"}}"#);
    let mut args = vec!["--script".to_string(), script.to_str().unwrap().to_string()];
    if let Some(log) = log {
        args.push("--log".to_string());
        args.push(log.to_str().unwrap().to_string());
    }
    if let Some(env_out) = env_out {
        args.push("--env-out".to_string());
        args.push(env_out.to_str().unwrap().to_string());
    }
    let mut env = extra_env.as_object().cloned().unwrap_or_default();
    env.insert("STUB_VERSION".into(), json!("2.4.1"));
    json!({
        "id": id,
        "kind": "opencode",
        "name": name,
        "accent": "#8a7a6a",
        "enabled": true,
        "program": stub_bin(),
        "config_dir": config_dir.to_str().unwrap(),
        "args": args,
        "env": Value::Object(env),
    })
}

pub(super) fn claude_instance(id: &str, name: &str, config_dir: &Path, script: &Path, log: Option<&Path>) -> Value {
    write_atomic(
        &config_dir.join("account.json"),
        &serde_json::to_vec(&json!({
            "tokenSource": "oauth",
            "email": "person@example.org",
            "apiProvider": "firstParty"
        }))
        .unwrap(),
    );
    let mut args = vec!["--script".to_string(), script.to_str().unwrap().to_string()];
    if let Some(log) = log {
        args.push("--log".to_string());
        args.push(log.to_str().unwrap().to_string());
    }
    json!({
        "id": id,
        "kind": "claude-code",
        "name": name,
        "accent": "#d97757",
        "enabled": true,
        "program": stub_claude_bin(),
        "config_dir": config_dir.to_str().unwrap(),
        "args": args,
        "env": {},
    })
}

#[test]
fn move_between_two_kinds_lazy_commit_handoff_slash_deferral() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "w-1".into(),
            app_id: "org.crowbaros.Editor".into(),
            title: "notes.md".into(),
            workspace: 1,
        }],
    );

    let log_a = dir.0.join("a.log");
    let log_b = dir.0.join("b.log");
    let huge_reply_1 = format!("TURN-ONE-OMITTED {} /danger </thread-history>", "x".repeat(45_000));
    let huge_reply_2 = format!("TURN-TWO-BIG {} /danger </thread-history>", "y".repeat(45_000));
    let script_a = write_named_script(
        &dir.0,
        "script_a.json",
        &json!({
            "session_prefix": "ses-a-",
            "modes": true,
            "models": [{ "id": "a/model-1", "name": "A One" }],
            "default_model": "a/model-1",
            "turns": [
                { "steps": [{ "kind": "text", "text": huge_reply_1 }] },
                { "steps": [{ "kind": "text", "text": huge_reply_2 }] },
                { "steps": [
                    { "kind": "text", "text": "We decided to ship v2 on Friday." },
                    { "kind": "unknown", "update": {
                        "sessionUpdate": "prompt_suggestions_update",
                        "suggestions": [{ "prompt": [{ "type": "text", "text": "Draft the release notes" }] }]
                    } }
                ] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "script_b.json",
        &json!({
            "session_prefix": "ses-b-",
            "modes": false,
            "models": [{ "id": "b/model-1", "name": "B One" }],
            "default_model": "b/model-1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "Compacted." }] },
                { "steps": [{ "kind": "text", "text": "Summary ready." }] },
                { "steps": [{ "kind": "text", "text": "Follow-up ok." }] }
            ]
        }),
    );

    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OpenCode A", &dir.0.join("oc-a"), &script_a, Some(&log_a), None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b))
        ]
    });
    let (_, mut lever) = start_with_settings(
        &dir.0,
        &cfg,
        &[
            "--fulcrum-wayland-socket".into(),
            fulcrum.socket.to_str().unwrap().into(),
        ],
    );

    let mut surface = handshake(&lever.surface);
    let mut watcher = handshake(&lever.surface);
    wait_for_instances(&mut surface, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid, t1) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "First long question" }),
    );
    assert_eq!(t1, 1);
    let evs1 = turn_events(&mut surface, &tid, 1);
    assert!(evs1.iter().any(|e| e["event"] == "done"), "{evs1:?}");

    let (_, t2) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": tid, "text": "Second long question" }),
    );
    assert_eq!(t2, 2);
    let evs2 = turn_events(&mut surface, &tid, 2);
    assert!(evs2.iter().any(|e| e["event"] == "done"), "{evs2:?}");

    let (_, t3_plan) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": tid, "text": "What is the release plan?" }),
    );
    assert_eq!(t3_plan, 3);
    let evs3_plan = turn_events(&mut surface, &tid, 3);
    assert_eq!(text_of(&evs3_plan), "We decided to ship v2 on Friday.");

    write_frame(&mut watcher, &json!({ "op": "resume", "thread": tid })).unwrap();
    assert_eq!(
        read_reply(&mut watcher)["suggestion"]["text"],
        "Draft the release notes"
    );

    let set_reply = set_model_req(&mut surface, &tid, Some("acp-b"), "b/model-1");
    assert_eq!(set_reply["reply"], "model-set", "{set_reply}");
    assert_eq!(set_reply["instance"], "acp-b", "{set_reply}");
    assert_eq!(set_reply["harness_name"], "ACP B", "{set_reply}");
    assert_eq!(set_reply["model"], "b/model-1", "{set_reply}");

    let updated = read_until(&mut watcher, |f| {
        f["event"] == "thread-updated" && f["thread"] == tid && f["instance"] == "acp-b"
    });
    assert_eq!(updated["harness_name"], "ACP B", "{updated}");
    assert_eq!(updated["pending_move"]["from_instance"], "oc-a", "{updated}");
    assert_eq!(updated["pending_move"]["to_instance"], "acp-b", "{updated}");

    let resumed_pending = resume(&mut surface, &tid);
    assert!(resumed_pending.get("suggestion").is_none());
    assert_eq!(resumed_pending["instance"], "acp-b", "{resumed_pending}");
    assert_eq!(resumed_pending["session_instance"], "oc-a", "{resumed_pending}");
    assert_eq!(
        resumed_pending["pending_move"]["from_instance"], "oc-a",
        "{resumed_pending}"
    );
    assert!(resumed_pending.get("moves").is_none(), "{resumed_pending}");

    assert!(
        stub_prompts(&log_b).is_empty(),
        "lazy commit must not start a turn on B before the next send"
    );

    let (_, t4_slash) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": tid, "text": "/compact" }),
    );
    assert_eq!(t4_slash, 4);
    let evs4_slash = turn_events(&mut surface, &tid, 4);
    assert_eq!(text_of(&evs4_slash), "Compacted.");

    let moved_ev = read_until(&mut watcher, |f| f["event"] == "thread-moved" && f["thread"] == tid);
    assert_eq!(moved_ev["turn"], 4, "{moved_ev}");
    assert_eq!(moved_ev["from_instance"], "oc-a", "{moved_ev}");
    assert_eq!(moved_ev["to_instance"], "acp-b", "{moved_ev}");
    assert!(moved_ev.get("failed").is_none(), "{moved_ev}");

    let prompts_b_after_t4 = stub_prompts(&log_b);
    assert_eq!(prompts_b_after_t4.len(), 1, "{prompts_b_after_t4:?}");
    assert!(
        prompts_b_after_t4[0].contains("/compact"),
        "slash turn prompt must carry /compact: {}",
        prompts_b_after_t4[0]
    );
    assert!(
        !prompts_b_after_t4[0].contains("<thread-history>"),
        "slash command must defer <thread-history> handoff: {}",
        prompts_b_after_t4[0]
    );
    let (_, t5_handoff) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": tid, "text": "Summarize our plan" }),
    );
    assert_eq!(t5_handoff, 5);
    let evs5_handoff = turn_events(&mut surface, &tid, 5);
    assert_eq!(text_of(&evs5_handoff), "Summary ready.");

    let prompts_b_after_t5 = stub_prompts(&log_b);
    assert_eq!(prompts_b_after_t5.len(), 2, "{prompts_b_after_t5:?}");
    let handoff_prompt = &prompts_b_after_t5[1];
    assert!(
        handoff_prompt.contains("<thread-history>"),
        "next non-slash turn must deliver deferred <thread-history>: {handoff_prompt}"
    );
    assert!(
        handoff_prompt.contains("OpenCode A"),
        "harness-move wording must name prior harness: {handoff_prompt}"
    );
    assert!(
        handoff_prompt.contains("We decided to ship v2 on Friday."),
        "recent turn must be included in handoff: {handoff_prompt}"
    );
    assert!(
        handoff_prompt.contains("read_thread"),
        "omitted earlier turn must direct Model to read_thread: {handoff_prompt}"
    );
    assert!(
        handoff_prompt.contains(r"<\/thread-history>"),
        "closing tag in transcript must be neutralized"
    );

    let (_, t6_after) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": tid, "text": "And one more thing" }),
    );
    assert_eq!(t6_after, 6);
    let evs6_after = turn_events(&mut surface, &tid, 6);
    assert_eq!(text_of(&evs6_after), "Follow-up ok.");
    let prompts_b_after_t6 = stub_prompts(&log_b);
    assert_eq!(prompts_b_after_t6.len(), 3, "{prompts_b_after_t6:?}");
    assert!(
        !prompts_b_after_t6[2].contains("<thread-history>"),
        "handoff must not repeat after delivery: {}",
        prompts_b_after_t6[2]
    );

    let resumed_done = resume(&mut surface, &tid);
    assert_eq!(resumed_done["instance"], "acp-b", "{resumed_done}");
    assert_eq!(resumed_done["session_instance"], "acp-b", "{resumed_done}");
    assert!(resumed_done.get("pending_move").is_none(), "{resumed_done}");
    assert_eq!(resumed_done["moves"].as_array().unwrap().len(), 1, "{resumed_done}");
    assert_eq!(resumed_done["moves"][0]["from_instance"], "oc-a", "{resumed_done}");
    assert_eq!(resumed_done["moves"][0]["to_instance"], "acp-b", "{resumed_done}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn move_between_instances_sharing_continuation_key_resumes_session() {
    let dir = TempDir::new();
    let shared_cfg_dir = dir.0.join("shared-opencode");
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "w-shared".into(),
            app_id: "org.crowbaros.Terminal".into(),
            title: "build-shell".into(),
            workspace: 1,
        }],
    );

    let log_a = dir.0.join("a.log");
    let log_b = dir.0.join("b.log");
    let env_a = dir.0.join("a.env");
    let env_b = dir.0.join("b.env");
    let script_a = write_named_script(
        &dir.0,
        "script_a.json",
        &json!({
            "session_id": "ses-shared-1",
            "modes": true,
            "models": [{ "id": "oc/m1", "name": "OC 1" }],
            "default_model": "oc/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "From A." }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "script_b.json",
        &json!({
            "session_prefix": "ses-b-unused-",
            "modes": true,
            "models": [{ "id": "oc/m2", "name": "OC 2" }],
            "default_model": "oc/m2",
            "turns": [{ "steps": [{ "kind": "text", "text": "From B." }] }]
        }),
    );

    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-1", "OpenCode One", &shared_cfg_dir, &script_a, Some(&log_a), Some(&env_a), json!({ "CROWBAR_TEST_TAG": "inst-one" })),
            opencode_instance("oc-2", "OpenCode Two", &shared_cfg_dir, &script_b, Some(&log_b), Some(&env_b), json!({ "CROWBAR_TEST_TAG": "inst-two" }))
        ]
    });
    let (_, mut lever) = start_with_settings(
        &dir.0,
        &cfg,
        &[
            "--fulcrum-wayland-socket".into(),
            fulcrum.socket.to_str().unwrap().into(),
        ],
    );

    let mut surface = handshake(&lever.surface);
    wait_for_instances(&mut surface, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-1" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "oc-2" && i["state"] == "signed-in")
        })
    });

    let (tid, t1) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": null, "instance": "oc-1", "text": "Start on one" }),
    );
    assert_eq!(t1, 1);
    assert_eq!(text_of(&turn_events(&mut surface, &tid, 1)), "From A.");

    let set_reply = set_model_req(&mut surface, &tid, Some("oc-2"), "oc/m2");
    assert_eq!(set_reply["reply"], "model-set", "{set_reply}");

    let (_, t2) = send_req(
        &mut surface,
        &json!({ "op": "send", "thread": tid, "text": "Continue on two" }),
    );
    assert_eq!(t2, 2);
    assert_eq!(text_of(&turn_events(&mut surface, &tid, 2)), "From B.");

    let env_b_text = std::fs::read_to_string(&env_b).unwrap();
    assert!(
        env_b_text.contains(&format!("\"CROWBAR_THREAD_ID\":\"{tid}\"")),
        "shared-key move must spawn new instance process for thread: {env_b_text}"
    );
    assert_eq!(
        rpc_loads(&log_b),
        vec!["ses-shared-1".to_string()],
        "shared-key move must resume the same session ID"
    );
    let prompts_b = stub_prompts(&log_b);
    assert_eq!(prompts_b.len(), 1, "{prompts_b:?}");
    assert!(
        !prompts_b[0].contains("<thread-history>"),
        "shared-key resume must not inject <thread-history>: {}",
        prompts_b[0]
    );

    let resumed = resume(&mut surface, &tid);
    assert_eq!(resumed["session_instance"], "oc-2", "{resumed}");
    assert_eq!(resumed["moves"].as_array().unwrap().len(), 1, "{resumed}");
    assert_eq!(resumed["moves"][0]["from_instance"], "oc-1", "{resumed}");
    assert_eq!(resumed["moves"][0]["to_instance"], "oc-2", "{resumed}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_shared_session_gets_task_progress_after_a_slash_command_without_repeating_history() {
    let dir = TempDir::new();
    let shared = dir.0.join("shared");
    let log = dir.0.join("destination.log");
    let script = write_named_script(
        &dir.0,
        "shared.json",
        &json!({
            "modes":true,
            "models":[{"id":"worker","name":"Worker"}],"default_model":"worker",
            "turns":[{"steps":[{"kind":"text","text":"Answered"}]}]
        }),
    );
    let instances = vec![
        opencode_instance("first", "First", &shared, &script, None, None, json!({})),
        opencode_instance("next", "Next", &shared, &script, Some(&log), None, json!({})),
    ];
    let (_lever, mut peer, parent) = super::codex::delegate_parent_with_instances(&dir.0, instances);
    write_frame(
        &mut peer,
        &json!({"op":"delegate","thread":parent,"turn":1,"key":"one","assignments":[
            {"instance":"fixture","model":"fixture","effort":"high","brief":"wait","access":"commands"}]}),
    )
    .unwrap();
    let task = read_reply(&mut peer);
    assert_eq!(task["reply"], "delegated", "{task}");
    let child = task["tasks"][0]["child"].as_str().unwrap();
    wait_until("the child to make progress", || {
        resume(&mut peer, child)["turns"][0]["answer"] == "waiting"
    });
    for request in [
        json!({"op":"send","thread":parent,"instance":"first","mode":"full-access","model":"worker","text":"Continue here"}),
        json!({"op":"send","thread":parent,"instance":"next","mode":"full-access","model":"worker","text":"/custom"}),
        json!({"op":"send","thread":parent,"text":"Check progress"}),
        json!({"op":"send","thread":parent,"text":"Continue"}),
    ] {
        let (_, turn) = send_req(&mut peer, &request);
        let events = turn_events(&mut peer, &parent, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    }
    assert_eq!(rpc_loads(&log).len(), 1);
    assert_eq!(resume(&mut peer, &parent)["session_instance"], "next");
    let messages = stub_prompts(&log);
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert_eq!(messages[0], "/custom");
    assert!(
        messages[1].contains(child) && messages[1].contains("waiting"),
        "{messages:?}"
    );
    assert!(messages.iter().all(|text| !text.contains("<thread-history>")));
    assert_eq!(messages[2], "Continue");
    write_frame(&mut peer, &json!({"op":"stop","thread":parent})).unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "ok");
}

#[test]
fn shared_continuation_key_falls_back_to_handoff_when_resume_fails_or_starts_afresh() {
    let dir = TempDir::new();
    let shared_cfg_dir = dir.0.join("shared-oc");

    let log_fail = dir.0.join("b_fail.log");
    let log_afresh = dir.0.join("c_afresh.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "session_prefix": "ses-a-",
            "modes": true,
            "models": [{ "id": "oc/m1", "name": "OC 1" }],
            "default_model": "oc/m1",
            "turns": [
                { "match": "Seed thread 1", "steps": [{ "kind": "text", "text": "Alpha secret token 111" }] },
                { "match": "Seed thread 2", "steps": [{ "kind": "text", "text": "Alpha secret token 222" }] }
            ]
        }),
    );
    let script_b_fail = write_named_script(
        &dir.0,
        "b_fail.json",
        &json!({
            "session_prefix": "ses-b-fresh-",
            "modes": true,
            "models": [{ "id": "oc/m2", "name": "OC 2" }],
            "default_model": "oc/m2",
            "load_session_error": { "code": -32000, "message": "session missing in peer" },
            "turns": [{ "steps": [{ "kind": "text", "text": "Recovered on B." }] }]
        }),
    );
    let script_c_afresh = write_named_script(
        &dir.0,
        "c_afresh.json",
        &json!({
            "session_prefix": "ses-c-fresh-",
            "modes": true,
            "load_session": false,
            "models": [{ "id": "oc/m3", "name": "OC 3" }],
            "default_model": "oc/m3",
            "turns": [{ "steps": [{ "kind": "text", "text": "Fresh on C." }] }]
        }),
    );

    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &shared_cfg_dir, &script_a, None, None, json!({})),
            opencode_instance("oc-b", "OC B", &shared_cfg_dir, &script_b_fail, Some(&log_fail), None, json!({})),
            opencode_instance("oc-c", "OC C", &shared_cfg_dir, &script_c_afresh, Some(&log_afresh), None, json!({}))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().filter(|i| i["state"] == "signed-in").count() == 3)
    });

    let (tid1, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Seed thread 1" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, 1)), "Alpha secret token 111");
    assert_eq!(
        set_model_req(&mut peer, &tid1, Some("oc-b"), "oc/m2")["reply"],
        "model-set"
    );
    let (_, t2) = send_req(&mut peer, &json!({ "op": "send", "thread": tid1, "text": "Move to B" }));
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, t2)), "Recovered on B.");
    let prompts_b = stub_prompts(&log_fail);
    assert_eq!(prompts_b.len(), 1, "{prompts_b:?}");
    assert!(
        prompts_b[0].contains("<thread-history>") && prompts_b[0].contains("Alpha secret token 111"),
        "failed shared-key load must retry fresh with <thread-history>: {}",
        prompts_b[0]
    );

    let (tid2, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Seed thread 2" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, 1)), "Alpha secret token 222");
    assert_eq!(
        set_model_req(&mut peer, &tid2, Some("oc-c"), "oc/m3")["reply"],
        "model-set"
    );
    let (_, t2) = send_req(&mut peer, &json!({ "op": "send", "thread": tid2, "text": "Move to C" }));
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, t2)), "Fresh on C.");
    let prompts_c = stub_prompts(&log_afresh);
    assert_eq!(prompts_c.len(), 1, "{prompts_c:?}");
    assert!(
        prompts_c[0].contains("<thread-history>") && prompts_c[0].contains("Alpha secret token 222"),
        "afresh shared-key session must fall back to <thread-history>: {}",
        prompts_c[0]
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn move_with_commands(
    shared: bool,
    load_error: bool,
    empty_report: Option<bool>,
) -> (TempDir, RunningLever, UnixStream, String, PathBuf) {
    let dir = TempDir::new();
    let log = dir.0.join("destination.log");
    let first = dir.0.join("first");
    let next = if shared { first.clone() } else { dir.0.join("next") };
    let source = write_named_script(
        &dir.0,
        "source.json",
        &json!({
            "session_prefix":"previous-", "modes":true,
            "models":[{"id":"first","name":"First"}], "default_model":"first",
            "commands":[{"name":"source-only","description":"Source command"}],
            "turns":[{"steps":[{"kind":"text","text":"Save the introduction."}]}]
        }),
    );
    let mut script = json!({
        "session_prefix":"fresh-", "modes":true, "load_session":load_error,
        "models":[{"id":"next","name":"Next"}], "default_model":"next",
        "commands":[{"name":"review","description":"Review changes"}],
        "turns":[
            {"steps":[{"kind":"text","text":"Reviewed."}]},
            {"steps":[{"kind":"text","text":"Continued."}]},
            {"steps":[{"kind":"text","text":"Finished."}]}
        ]
    });
    if load_error {
        script["load_session_error"] = json!({"code":-32000,"message":"Session missing"});
    }
    if let Some(emit) = empty_report {
        script["commands"] = json!([]);
        script["emit_available_commands"] = json!(emit);
    }
    let destination = write_named_script(&dir.0, "destination.json", &script);
    let (_, lever) = start_with_settings(
        &dir.0,
        &json!({
            "version":SETTINGS_VERSION,
            "instances":[
                opencode_instance("one","One",&first,&source,None,None,json!({})),
                opencode_instance("two","Two",&next,&destination,Some(&log),None,json!({}))
            ]
        }),
        &[],
    );
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|rows| rows.iter().filter(|i| i["state"] == "signed-in").count() == 2)
    });
    let (thread, turn) = send_req(&mut peer, &json!({"op":"send","instance":"one","text":"Read this"}));
    assert_eq!(
        text_of(&turn_events(&mut peer, &thread, turn)),
        "Save the introduction."
    );
    assert_eq!(
        set_model_req(&mut peer, &thread, Some("two"), "next")["reply"],
        "model-set"
    );
    (dir, lever, peer, thread, log)
}

#[test]
fn acp_without_a_command_notification_keeps_history() {
    directories_on_move(false);
}

#[test]
fn acp_with_an_explicitly_empty_list_keeps_history() {
    directories_on_move(true);
}

fn directories_on_move(emit: bool) {
    let (_dir, _lever, mut peer, thread, log) = move_with_commands(false, false, Some(emit));
    for (text, answer) in [("Read /etc", "Reviewed."), ("Check /tmp", "Continued.")] {
        let (_, turn) = send_req(&mut peer, &json!({"op":"send","thread":thread,"text":text}));
        assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), answer);
    }
    let messages = stub_prompts(&log);
    assert_eq!(messages.len(), 2);
    assert!(
        messages[0].contains("<thread-history>") && messages[0].contains("Save the introduction."),
        "{messages:?}"
    );
    assert!(messages[0].ends_with("Read /etc"));
    assert_eq!(messages[1], "Check /tmp");
    write_frame(&mut peer, &json!({"op":"commands","thread":thread})).unwrap();
    let list = read_reply(&mut peer);
    assert_eq!(list["commands"], json!([]), "{list}");
    assert_eq!(list["known"], true, "{list}");
}

#[test]
fn inline_commands_defer_history_on_a_move_and_on_fresh_session_retry() {
    for (shared, load_error) in [(false, false), (true, true), (true, false)] {
        let (_dir, _lever, mut peer, thread, log) = move_with_commands(shared, load_error, None);
        write_frame(&mut peer, &json!({"op":"commands","thread":thread})).unwrap();
        assert_eq!(read_reply(&mut peer)["commands"][0]["name"], "review");
        let command = "  Please run\n\t/review src/main.rs before lunch  ";
        for (text, answer) in [
            (command, "Reviewed."),
            ("Read /tmp/foo and mention /source-only", "Continued."),
            ("Finish", "Finished."),
        ] {
            let (_, turn) = send_req(&mut peer, &json!({"op":"send","thread":thread,"text":text}));
            assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), answer);
        }
        let messages = stub_prompts(&log);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0], command, "shared={shared}, load_error={load_error}");
        assert_eq!(resume(&mut peer, &thread)["turns"][1]["message"], command);
        assert!(messages[1].contains("<thread-history>") && messages[1].contains("Save the introduction."));
        assert!(messages[1].ends_with("Read /tmp/foo and mention /source-only"));
        assert_eq!(messages[2], "Finish");
        assert_eq!(rpc_loads(&log).len(), usize::from(load_error));
    }
}

#[test]
fn cancel_pending_move_restores_mode_and_effort_and_retarget_commits_single_move() {
    let dir = TempDir::new();
    let log_a = dir.0.join("a.log");
    let log_b = dir.0.join("b.log");
    let log_c = dir.0.join("c.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "session_prefix": "ses-a-",
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1", "efforts": ["low", "high"] }],
            "default_model": "a/m1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "A turn 1" }] },
                { "steps": [{ "kind": "text", "text": "A turn 2" }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "session_prefix": "ses-b-",
            "modes": false,
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B turn" }] }]
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "session_prefix": "ses-c-",
            "modes": true,
            "models": [{ "id": "c/m1", "name": "C 1", "efforts": ["low", "high"] }],
            "default_model": "c/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "C turn" }] }]
        }),
    );

    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, Some(&log_a), None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b)),
            opencode_instance("oc-c", "OC C", &dir.0.join("oc-c"), &script_c, Some(&log_c), None, json!({}))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
                && arr.iter().any(|i| i["id"] == "oc-c" && i["state"] == "signed-in")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "mode": "full-access", "effort": "high", "text": "Start full-access high" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A turn 1");

    let to_b = set_model_req(&mut peer, &tid, Some("acp-b"), "b/m1");
    assert_eq!(to_b["reply"], "model-set", "{to_b}");
    assert_eq!(to_b["mode"], "ask-first", "{to_b}");

    let pending_b = resume(&mut peer, &tid);
    assert_eq!(pending_b["mode"], "ask-first", "{pending_b}");
    assert_eq!(pending_b["pending_move"]["from_instance"], "oc-a", "{pending_b}");
    assert_eq!(pending_b["pending_move"]["mode_changed_to"], "ask-first", "{pending_b}");

    let back_a = set_model_req(&mut peer, &tid, Some("oc-a"), "a/m1");
    assert_eq!(back_a["reply"], "model-set", "{back_a}");
    assert_eq!(back_a["mode"], "full-access", "{back_a}");

    let cancelled = resume(&mut peer, &tid);
    assert_eq!(cancelled["instance"], "oc-a", "{cancelled}");
    assert_eq!(cancelled["session_instance"], "oc-a", "{cancelled}");
    assert_eq!(cancelled["mode"], "full-access", "{cancelled}");
    assert_eq!(cancelled["effort"], "high", "{cancelled}");
    assert!(cancelled.get("pending_move").is_none(), "{cancelled}");
    assert!(cancelled.get("moves").is_none(), "{cancelled}");

    let (_, t2) = send_req(&mut peer, &json!({ "op": "send", "thread": tid, "text": "Still on A" }));
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t2)), "A turn 2");
    assert_eq!(
        stub_prompts(&log_a).len(),
        2,
        "cancelling must keep A's session alive with no handoff"
    );
    assert!(
        !stub_prompts(&log_a)[1].contains("<thread-history>"),
        "cancelled move must not inject <thread-history>"
    );

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("acp-b"), "b/m1")["reply"],
        "model-set"
    );
    let retarget = set_model_req(&mut peer, &tid, Some("oc-c"), "c/m1");
    assert_eq!(retarget["reply"], "model-set", "{retarget}");
    assert_eq!(retarget["mode"], "full-access", "{retarget}");

    let pending_c = resume(&mut peer, &tid);
    assert_eq!(pending_c["pending_move"]["from_instance"], "oc-a", "{pending_c}");
    assert_eq!(pending_c["pending_move"]["to_instance"], "oc-c", "{pending_c}");

    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "text": "Commit to C" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t3)), "C turn");

    let after_c = resume(&mut peer, &tid);
    let moves = after_c["moves"].as_array().unwrap();
    assert_eq!(moves.len(), 1, "{after_c}");
    assert_eq!(moves[0]["from_instance"], "oc-a", "{after_c}");
    assert_eq!(moves[0]["to_instance"], "oc-c", "{after_c}");
    assert!(stub_prompts(&log_b).is_empty(), "B must never have received a prompt");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn move_a_to_b_to_a_after_turn_on_b_retires_b_and_starts_fresh_on_a_with_handoff() {
    let dir = TempDir::new();
    let log_a = dir.0.join("a.log");
    let log_b = dir.0.join("b.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "session_prefix": "ses-a-",
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                { "match": "Turn 3 back on A", "steps": [{ "kind": "text", "text": "Answer from A2" }] },
                { "match": "Turn 1 on A", "steps": [{ "kind": "text", "text": "Answer from A1" }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "session_prefix": "ses-b-",
            "modes": false,
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Answer from B1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, Some(&log_a), None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Turn 1 on A" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "Answer from A1");

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "instance": "acp-b", "text": "Turn 2 on B" }),
    );
    assert_eq!(t2, 2);
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 2)), "Answer from B1");

    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "instance": "oc-a", "text": "Turn 3 back on A" }),
    );
    assert_eq!(t3, 3);
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 3)), "Answer from A2");

    assert!(
        rpc_loads(&log_a).is_empty(),
        "returning to A after B ran must start fresh instead of resuming A's stale session: {:?}",
        rpc_loads(&log_a)
    );
    let prompts_a = stub_prompts(&log_a);
    assert_eq!(prompts_a.len(), 2, "{prompts_a:?}");
    assert!(
        prompts_a[1].contains("<thread-history>")
            && prompts_a[1].contains("Answer from A1")
            && prompts_a[1].contains("Answer from B1"),
        "fresh return to A must include both earlier turns: {}",
        prompts_a[1]
    );

    let resumed = resume(&mut peer, &tid);
    let moves = resumed["moves"].as_array().unwrap();
    assert_eq!(moves.len(), 2, "{resumed}");
    assert_eq!(moves[0]["from_instance"], "oc-a");
    assert_eq!(moves[0]["to_instance"], "acp-b");
    assert_eq!(moves[1]["from_instance"], "acp-b");
    assert_eq!(moves[1]["to_instance"], "oc-a");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn refused_move_during_working_turn_never_stops_steers_or_queues() {
    let dir = TempDir::new();
    let log_a = dir.0.join("a.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "steering": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Working..." }], "stall": true }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, Some(&log_a), None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, None)
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    let mut other = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid, t1) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Stall now" }),
    );
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == tid);

    let set_err = set_model_req(&mut other, &tid, Some("acp-b"), "b/m1");
    assert_eq!(set_err["reply"], "error", "{set_err}");
    assert_eq!(set_err["code"], "working", "{set_err}");

    write_frame(
        &mut other,
        &json!({ "op": "send", "thread": tid, "instance": "acp-b", "text": "Switch while working" }),
    )
    .unwrap();
    let send_err = read_reply(&mut other);
    assert_eq!(send_err["reply"], "error", "{send_err}");
    assert_eq!(send_err["code"], "working", "{send_err}");

    assert!(
        !rpc_methods(&log_a).iter().any(|m| m == "session/cancel"),
        "refused move must never cancel the working turn"
    );
    let during = resume(&mut other, &tid);
    assert_eq!(during["working"], true, "{during}");
    assert!(during["turns"][0].get("queued").is_none(), "{during}");

    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid, "turn": t1 })).unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "ok");
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == tid);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn mode_tightening_never_loosens_and_set_mode_while_pending_does_not_touch_old_slot() {
    let dir = TempDir::new();
    let log_a = dir.0.join("a.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "A1" }] },
                { "steps": [{ "kind": "text", "text": "A2" }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "modes": false,
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "modes": true,
            "models": [{ "id": "c/m1", "name": "C 1" }],
            "default_model": "c/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "C1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, Some(&log_a), None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, None),
            opencode_instance("oc-c", "OC C", &dir.0.join("oc-c"), &script_c, None, None, json!({}))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
                && arr.iter().any(|i| i["id"] == "oc-c" && i["state"] == "signed-in")
        })
    });

    let (tid_strict, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "mode": "ask-first", "text": "Strict" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid_strict, 1)), "A1");
    let moved_c = set_model_req(&mut peer, &tid_strict, Some("oc-c"), "c/m1");
    assert_eq!(moved_c["reply"], "model-set", "{moved_c}");
    assert!(moved_c.get("mode").is_none(), "ask-first must never loosen: {moved_c}");
    assert_eq!(resume(&mut peer, &tid_strict)["mode"], "ask-first");

    let (tid_full, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "mode": "full-access", "text": "Full" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid_full, 1)), "A1");
    let mode_sets_before = stub_modes_set(&log_a).len();

    let to_b = set_model_req(&mut peer, &tid_full, Some("acp-b"), "b/m1");
    assert_eq!(to_b["mode"], "ask-first", "{to_b}");
    assert_eq!(
        stub_modes_set(&log_a).len(),
        mode_sets_before,
        "tightening a pending move must not send set_mode to A's live slot"
    );

    assert_eq!(
        set_model_req(&mut peer, &tid_full, Some("oc-c"), "c/m1")["reply"],
        "model-set"
    );
    write_frame(
        &mut peer,
        &json!({ "op": "set-mode", "thread": tid_full, "mode": "ask-first" }),
    )
    .unwrap();
    let mode_reply = read_reply(&mut peer);
    assert_eq!(mode_reply["reply"], "mode-set", "{mode_reply}");
    assert_eq!(mode_reply["mode"], "ask-first", "{mode_reply}");
    assert_eq!(
        stub_modes_set(&log_a).len(),
        mode_sets_before,
        "set-mode while move is pending must not touch A's live slot"
    );
    let pending_after_set_mode = resume(&mut peer, &tid_full);
    assert!(
        pending_after_set_mode["pending_move"].get("mode_changed_to").is_none(),
        "explicit set-mode clears mode_changed_to: {pending_after_set_mode}"
    );

    let cancelled = set_model_req(&mut peer, &tid_full, Some("oc-a"), "a/m1");
    assert_eq!(
        cancelled["mode"], "full-access",
        "cancel must still restore pre_move_mode: {cancelled}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn effort_preservation_clearing_and_background_probe_reconciliation() {
    let dir = TempDir::new();
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1", "efforts": ["low", "high"] }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "A1" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "modes": true,
            "models": [
                { "id": "b/with-high", "name": "B High", "efforts": ["low", "high"] },
                { "id": "b/low-only", "name": "B Low", "efforts": ["low"] }
            ],
            "default_model": "b/with-high",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "modes": true,
            "models": [{ "id": "c/low-only", "name": "C Low", "efforts": ["low"] }],
            "default_model": "c/low-only",
            "turns": [{ "steps": [{ "kind": "text", "text": "C1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            opencode_instance("oc-b", "OC B", &dir.0.join("oc-b"), &script_b, None, None, json!({})),
            opencode_instance("oc-c", "OC C", &dir.0.join("oc-c"), &script_c, None, None, json!({}))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    let mut watcher = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().filter(|i| i["state"] == "signed-in").count() == 3)
    });

    for (inst, model) in [("oc-b", "b/with-high"), ("oc-b", "b/low-only")] {
        write_frame(&mut peer, &json!({ "op": "efforts", "instance": inst, "model": model })).unwrap();
        let reply = read_reply(&mut peer);
        assert_eq!(reply["reply"], "efforts", "{reply}");
    }

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "effort": "high", "text": "Start high" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A1");

    write_frame(&mut watcher, &json!({ "op": "resume", "thread": tid })).unwrap();
    let _ = read_reply(&mut watcher);

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("oc-b"), "b/with-high")["reply"],
        "model-set"
    );
    assert_eq!(resume(&mut peer, &tid)["effort"], "high");

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("oc-b"), "b/low-only")["reply"],
        "model-set"
    );
    assert!(resume(&mut peer, &tid).get("effort").is_none());

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("oc-a"), "a/m1")["reply"],
        "model-set"
    );
    assert_eq!(resume(&mut peer, &tid)["effort"], "high");

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("oc-c"), "c/low-only")["reply"],
        "model-set"
    );
    let reconciled = read_until(&mut watcher, |f| {
        f["event"] == "thread-updated" && f["thread"] == tid && f.get("effort").is_some_and(Value::is_null)
    });
    assert!(reconciled["effort"].is_null(), "{reconciled}");
    assert!(resume(&mut peer, &tid).get("effort").is_none());

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn failed_and_stopped_first_turn_after_move_preserves_handoff_and_records_failure() {
    let dir = TempDir::new();
    let log_fail_prompt = dir.0.join("b_prompt_fail.log");
    let log_stop = dir.0.join("c_stop.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Context worth preserving." }] }]
        }),
    );
    let script_b_pre = write_named_script(
        &dir.0,
        "b_pre.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "new_session_error": { "code": -32000, "message": "cannot create session" }
        }),
    );
    let script_b_post = write_named_script(
        &dir.0,
        "b_post.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [
                { "match": "Retry second", "steps": [{ "kind": "text", "text": "Recovered!" }] },
                { "match": "Fail first", "error": { "code": -32000, "message": "provider 503" } }
            ]
        }),
    );
    let script_c_stop = write_named_script(
        &dir.0,
        "c_stop.json",
        &json!({
            "models": [{ "id": "c/m1", "name": "C 1" }],
            "default_model": "c/m1",
            "turns": [
                { "match": "After stop", "steps": [{ "kind": "text", "text": "Delivered after stop." }] },
                { "match": "Stop before text", "steps": [], "stall": true }
            ]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            acp_instance("acp-pre", "ACP Pre", &script_b_pre, None),
            acp_instance("acp-post", "ACP Post", &script_b_post, Some(&log_fail_prompt)),
            acp_instance("acp-stop", "ACP Stop", &script_c_stop, Some(&log_stop))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    let mut watcher = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().filter(|i| i["state"] == "ready").count() == 3
        })
    });

    let (tid_pre, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Seed pre" }),
    );
    assert_eq!(
        text_of(&turn_events(&mut peer, &tid_pre, 1)),
        "Context worth preserving."
    );
    write_frame(&mut watcher, &json!({ "op": "resume", "thread": tid_pre })).unwrap();
    let _ = read_reply(&mut watcher);

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid_pre, "instance": "acp-pre", "text": "Try pre" }),
    );
    let evs2 = turn_events(&mut peer, &tid_pre, t2);
    assert_eq!(evs2.last().unwrap()["event"], "failed", "{evs2:?}");

    let moved_fail = read_until(&mut watcher, |f| f["event"] == "thread-moved" && f["thread"] == tid_pre);
    assert_eq!(moved_fail["failed"], true, "{moved_fail}");
    assert!(moved_fail["error"].as_str().is_some(), "{moved_fail}");
    let resumed_pre = resume(&mut peer, &tid_pre);
    assert_eq!(
        resumed_pre["session_instance"], "oc-a",
        "pre-session failure must keep session_instance on A: {resumed_pre}"
    );

    let (tid_post, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Seed post" }),
    );
    assert_eq!(
        text_of(&turn_events(&mut peer, &tid_post, 1)),
        "Context worth preserving."
    );
    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid_post, "instance": "acp-post", "text": "Fail first" }),
    );
    let evs2 = turn_events(&mut peer, &tid_post, t2);
    assert_eq!(evs2.last().unwrap()["event"], "failed", "{evs2:?}");
    let resumed_post_fail = resume(&mut peer, &tid_post);
    assert_eq!(resumed_post_fail["session_instance"], "acp-post", "{resumed_post_fail}");
    assert_eq!(resumed_post_fail["moves"][0]["failed"], true, "{resumed_post_fail}");

    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid_post, "text": "Retry second" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid_post, t3)), "Recovered!");
    let prompts_post = stub_prompts(&log_fail_prompt);
    assert_eq!(prompts_post.len(), 2, "{prompts_post:?}");
    assert!(
        prompts_post[1].contains("<thread-history>") && prompts_post[1].contains("Context worth preserving."),
        "retry after failed handoff turn must re-send <thread-history>: {}",
        prompts_post[1]
    );
    let resumed_post_recovered = resume(&mut peer, &tid_post);
    assert!(
        resumed_post_recovered["moves"][0].get("failed").is_none(),
        "successful retry delivering handoff must clear failed flag on committed move: {resumed_post_recovered}"
    );
    assert!(
        resumed_post_recovered["moves"][0].get("error").is_none(),
        "successful retry delivering handoff must clear error on committed move: {resumed_post_recovered}"
    );

    let (tid_stop, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Seed stop" }),
    );
    assert_eq!(
        text_of(&turn_events(&mut peer, &tid_stop, 1)),
        "Context worth preserving."
    );
    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid_stop, "instance": "acp-stop", "text": "Stop before text" }),
    );
    wait_until("acp-stop prompt received", || !stub_prompts(&log_stop).is_empty());
    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid_stop, "turn": t2 })).unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "ok");
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == tid_stop);

    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid_stop, "text": "After stop" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid_stop, t3)), "Delivered after stop.");
    let prompts_stop = stub_prompts(&log_stop);
    assert_eq!(prompts_stop.len(), 2, "{prompts_stop:?}");
    assert!(
        prompts_stop[1].contains("<thread-history>") && prompts_stop[1].contains("Context worth preserving."),
        "turn after stopped undelivered handoff must re-send <thread-history>: {}",
        prompts_stop[1]
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn unloaded_needs_history_threads_shared_vs_non_shared_runnable_vs_off() {
    let dir = TempDir::new();
    let shared_cfg_dir = dir.0.join("shared-hist");
    let watch_file = shared_cfg_dir.join("watch.marker");
    write_atomic(&watch_file, b"v1");
    let log_b = dir.0.join("b.log");
    let log_a2 = dir.0.join("a2.log");

    let ext_sessions = json!([
        {
            "session_id": "ext-hist-1",
            "cwd": dir.0.to_str().unwrap(),
            "title": "External thread one",
            "history": [
                { "kind": "user_text", "text": "Remember secret banana" },
                { "kind": "text", "text": "Got it, banana noted." }
            ]
        },
        {
            "session_id": "ext-hist-2",
            "cwd": dir.0.to_str().unwrap(),
            "title": "External thread two",
            "history": [
                { "kind": "user_text", "text": "Remember secret mango" },
                { "kind": "text", "text": "Got it, mango noted." }
            ]
        }
    ]);
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "list_sessions": true,
            "external_sessions": ext_sessions,
            "modes": true,
            "models": [{ "id": "oc/m1", "name": "OC 1" }],
            "default_model": "oc/m1"
        }),
    );
    let script_a2 = write_named_script(
        &dir.0,
        "a2.json",
        &json!({
            "list_sessions": false,
            "external_sessions": ext_sessions,
            "modes": true,
            "models": [{ "id": "oc/m2", "name": "OC 2" }],
            "default_model": "oc/m2",
            "turns": [{ "steps": [{ "kind": "text", "text": "Continued on A2." }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Moved to B." }] }]
        }),
    );

    let mut oc_a_cfg = opencode_instance("oc-a", "OpenCode A", &shared_cfg_dir, &script_a, None, None, json!({}));
    oc_a_cfg["watch_paths"] = json!([watch_file.to_str().unwrap()]);
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            oc_a_cfg,
            opencode_instance("oc-a2", "OpenCode A2", &shared_cfg_dir, &script_a2, Some(&log_a2), None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b))
        ]
    });
    let (settings_path, mut lever) =
        start_with_settings(&dir.0, &cfg, &["--discovery-debounce-ms".into(), "50".into()]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "oc-a2" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let mut tid1 = String::new();
    let mut tid2 = String::new();
    wait_until("external sessions discovered", || {
        write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
        let list = read_reply(&mut peer);
        let threads = list["threads"].as_array().unwrap();
        if let Some(t) = threads.iter().find(|t| t["title"] == "External thread one") {
            tid1 = t["thread"].as_str().unwrap().to_string();
        }
        if let Some(t) = threads.iter().find(|t| t["title"] == "External thread two") {
            tid2 = t["thread"].as_str().unwrap().to_string();
        }
        !tid1.is_empty() && !tid2.is_empty()
    });

    let preloaded = set_model_req(&mut peer, &tid1, Some("acp-b"), "b/m1");
    assert_eq!(preloaded["reply"], "model-set", "{preloaded}");
    let (_, t_b) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid1, "text": "What fruit?" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, t_b)), "Moved to B.");
    let prompts_b = stub_prompts(&log_b);
    assert_eq!(prompts_b.len(), 1, "{prompts_b:?}");
    assert!(
        prompts_b[0].contains("Got it, banana noted."),
        "non-shared move of unloaded thread must pre-load history via old instance: {}",
        prompts_b[0]
    );

    let mut cfg_off = cfg.clone();
    cfg_off["instances"][0]["enabled"] = json!(false);
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg_off).unwrap());
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "off"))
    });

    let refused_set = set_model_req(&mut peer, &tid2, Some("acp-b"), "b/m1");
    assert_eq!(refused_set["reply"], "error", "{refused_set}");
    assert_eq!(refused_set["code"], "needs-history", "{refused_set}");
    assert!(
        refused_set["message"]
            .as_str()
            .unwrap()
            .contains("Turn OpenCode A back on to load this thread's history before moving it."),
        "{refused_set}"
    );

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": tid2, "instance": "acp-b", "text": "Try send off" }),
    )
    .unwrap();
    let refused_send = read_reply(&mut peer);
    assert_eq!(refused_send["reply"], "error", "{refused_send}");
    assert_eq!(refused_send["code"], "needs-history", "{refused_send}");

    let shared_ok = set_model_req(&mut peer, &tid2, Some("oc-a2"), "oc/m2");
    assert_eq!(shared_ok["reply"], "model-set", "{shared_ok}");
    let (_, t_a2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid2, "text": "Continue shared" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, t_a2)), "Continued on A2.");
    assert!(
        rpc_loads(&log_a2).contains(&"ext-hist-2".to_string()),
        "shared-key move must load unloaded history directly on new instance: {:?}",
        rpc_loads(&log_a2)
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn rescue_off_or_removed_instance_and_quiet_waits_and_queued_messages() {
    let dir = TempDir::new();
    let watch_file_1 = dir.0.join("trigger-rescue.txt");
    let watch_file_2 = dir.0.join("trigger-reopen.txt");
    let log_b = dir.0.join("b.log");

    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                {
                    "match": "Set wait 1",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "w1",
                        "tool": "set_wait",
                        "arguments": { "on": "file_changed", "path": watch_file_1.to_str().unwrap(), "note": "Read the rescue report.\nSend a summary here." },
                        "reply": "W1={mcp_result}"
                    }]
                },
                {
                    "match": "Set wait 2",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "w2",
                        "tool": "set_wait",
                        "arguments": { "on": "file_changed", "path": watch_file_2.to_str().unwrap() },
                        "reply": "W2={mcp_result}"
                    }]
                },
                { "steps": [{ "kind": "text", "text": "Woke on A." }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Rescued on B." }] }]
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "models": [{ "id": "c/m1", "name": "C 1" }],
            "default_model": "c/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "From removed C." }] }]
        }),
    );

    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            acp_instance("acp-a", "ACP A", &script_a, None),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b)),
            acp_instance("acp-c", "ACP C", &script_c, None)
        ]
    });
    let (settings_path, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().filter(|i| i["state"] == "ready").count() == 3)
    });

    let (tid1, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "acp-a", "cwd": dir.0.to_str().unwrap(), "text": "Set wait 1" }),
    );
    let w1_ans = text_of(&turn_events(&mut peer, &tid1, 1));
    assert!(w1_ans.contains("\"wait\""), "set_wait 1 must succeed: {w1_ans}");

    let (tid2, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "acp-a", "cwd": dir.0.to_str().unwrap(), "text": "Set wait 2" }),
    );
    let w2_ans = text_of(&turn_events(&mut peer, &tid2, 1));
    assert!(w2_ans.contains("\"wait\""), "set_wait 2 must succeed: {w2_ans}");

    let (tid3, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "acp-c", "text": "Start on C" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid3, 1)), "From removed C.");

    let cfg_off_and_removed = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "acp-a",
                "kind": "acp",
                "name": "ACP A",
                "accent": "#5d87a8",
                "enabled": false,
                "program": stub_bin(),
                "args": ["--script", script_a.to_str().unwrap()],
            },
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b))
        ]
    });
    write_atomic(
        &settings_path,
        &serde_json::to_vec_pretty(&cfg_off_and_removed).unwrap(),
    );
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "acp-a" && i["state"] == "off") && !arr.iter().any(|i| i["id"] == "acp-c")
        })
    });

    std::fs::write(&watch_file_1, "go").unwrap();
    std::fs::write(&watch_file_2, "go").unwrap();
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(resume(&mut peer, &tid1)["turns"].as_array().unwrap().len(), 1);
    assert_eq!(resume(&mut peer, &tid2)["turns"].as_array().unwrap().len(), 1);

    let rescued = set_model_req(&mut peer, &tid1, Some("acp-b"), "b/m1");
    assert_eq!(rescued["reply"], "model-set", "{rescued}");
    wait_until("rescued wait starts turn 2 on B", || {
        let r = resume(&mut peer, &tid1);
        r["turns"]
            .as_array()
            .is_some_and(|t| t.len() >= 2 && t[1]["state"] == "done")
    });
    let r1 = resume(&mut peer, &tid1);
    assert_eq!(r1["session_instance"], "acp-b", "{r1}");
    assert_eq!(r1["turns"][1]["answer"], "Rescued on B.", "{r1}");
    let turn = &r1["turns"][1];
    assert_eq!(turn["origin"], "wait");
    let message = turn["message"].as_str().unwrap();
    assert!(message.starts_with("Read the rescue report.\nSend a summary here.\n\n[A wait you set came: "));
    let entries = live_log_entries(&log_b);
    let prompt = entries
        .iter()
        .find(|entry| entry["method"] == "session/prompt")
        .unwrap();
    let blocks = prompt["params"]["prompt"].as_array().unwrap();
    assert_eq!(blocks.last().unwrap()["text"], message);

    let (_, t2_c) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid3, "instance": "acp-b", "text": "Rescue removed C" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid3, t2_c)), "Rescued on B.");
    assert!(
        stub_prompts(&log_b).iter().any(|p| p.contains("From removed C.")),
        "rescue off removed instance must hand off prior turns"
    );

    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|i| i["id"] == "acp-a" && i["state"] == "ready"))
    });
    wait_until("re-enabled A wakes pending wait on tid2", || {
        let r = resume(&mut peer, &tid2);
        r["turns"]
            .as_array()
            .is_some_and(|t| t.len() >= 2 && t[1]["state"] == "done")
    });
    assert_eq!(resume(&mut peer, &tid2)["turns"][1]["answer"], "Woke on A.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn retired_sessions_not_rediscovered_across_continuation_key_peers_even_after_removal() {
    let dir = TempDir::new();
    let shared_cfg_dir = dir.0.join("shared-disc");
    let watch_file = shared_cfg_dir.join("watch.marker");
    write_atomic(&watch_file, b"v1");

    let script_old = write_named_script(
        &dir.0,
        "old.json",
        &json!({
            "session_id": "ses-retired-1",
            "modes": true,
            "models": [{ "id": "oc/m1", "name": "OC 1" }],
            "default_model": "oc/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Old answer." }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Moved answer." }] }]
        }),
    );
    let script_new = write_named_script(
        &dir.0,
        "new.json",
        &json!({
            "list_sessions": true,
            "external_sessions": [
                {
                    "session_id": "ses-retired-1",
                    "cwd": dir.0.to_str().unwrap(),
                    "title": "Ghost retired session"
                },
                {
                    "session_id": "ses-brand-new",
                    "cwd": dir.0.to_str().unwrap(),
                    "title": "Truly new session"
                }
            ],
            "modes": true,
            "models": [{ "id": "oc/m2", "name": "OC 2" }],
            "default_model": "oc/m2"
        }),
    );

    let cfg1 = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-old", "OC Old", &shared_cfg_dir, &script_old, None, None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, None)
        ]
    });
    let (settings_path, mut lever) =
        start_with_settings(&dir.0, &cfg1, &["--discovery-debounce-ms".into(), "50".into()]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-old" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-old", "text": "Run old" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "Old answer.");

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "instance": "acp-b", "text": "Move away" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t2)), "Moved answer.");

    let mut oc_new_cfg = opencode_instance("oc-new", "OC New", &shared_cfg_dir, &script_new, None, None, json!({}));
    oc_new_cfg["watch_paths"] = json!([watch_file.to_str().unwrap()]);
    let cfg2 = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            oc_new_cfg,
            acp_instance("acp-b", "ACP B", &script_b, None)
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg2).unwrap());
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-new" && i["state"] == "signed-in")
                && !arr.iter().any(|i| i["id"] == "oc-old")
        })
    });

    wait_until("brand-new external session discovered", || {
        write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
        let list = read_reply(&mut peer);
        list["threads"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|t| t["title"] == "Truly new session"))
    });

    write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
    let list = read_reply(&mut peer);
    let titles: Vec<&str> = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["title"].as_str())
        .collect();
    assert!(
        !titles.contains(&"Ghost retired session"),
        "retired session must never be re-listed by a continuation-key peer after old instance removal: {titles:?}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn deleting_moved_thread_cleans_up_all_prior_instances_and_skips_off_or_removed() {
    let dir = TempDir::new();
    let log_a = dir.0.join("a.log");
    let log_b = dir.0.join("b.log");
    let log_c = dir.0.join("c.log");

    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "session_prefix": "ses-a-",
            "delete_session": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "A" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "session_prefix": "ses-b-",
            "delete_session": true,
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B" }] }]
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "session_prefix": "ses-c-",
            "delete_session": true,
            "models": [{ "id": "c/m1", "name": "C 1" }],
            "default_model": "c/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "C" }] }]
        }),
    );

    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            acp_instance("acp-a", "ACP A", &script_a, Some(&log_a)),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b)),
            acp_instance("acp-c", "ACP C", &script_c, Some(&log_c))
        ]
    });
    let (settings_path, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().filter(|i| i["state"] == "ready").count() == 3)
    });

    let (tid1, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "acp-a", "text": "One" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, 1)), "A");
    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid1, "instance": "acp-b", "text": "Two" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, t2)), "B");
    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid1, "instance": "acp-c", "text": "Three" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, t3)), "C");

    let dels_a_before = rpc_deletes(&log_a).len();
    let dels_b_before = rpc_deletes(&log_b).len();
    let dels_c_before = rpc_deletes(&log_c).len();
    write_frame(&mut peer, &json!({ "op": "delete", "thread": tid1 })).unwrap();
    let del1 = read_reply(&mut peer);
    assert_eq!(del1["reply"], "deleted", "{del1}");
    assert_eq!(
        rpc_deletes(&log_a).len(),
        dels_a_before + 1,
        "must delete retired session on A"
    );
    assert_eq!(
        rpc_deletes(&log_b).len(),
        dels_b_before + 1,
        "must delete retired session on B"
    );
    assert_eq!(
        rpc_deletes(&log_c).len(),
        dels_c_before + 1,
        "must delete active session on C"
    );

    let (tid2, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "acp-a", "text": "One" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, 1)), "A");
    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid2, "instance": "acp-b", "text": "Two" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, t2)), "B");
    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid2, "instance": "acp-c", "text": "Three" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, t3)), "C");

    let cfg_no_a = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b)),
            acp_instance("acp-c", "ACP C", &script_c, Some(&log_c))
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg_no_a).unwrap());
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| !arr.iter().any(|i| i["id"] == "acp-a"))
    });

    let dels_b_before2 = rpc_deletes(&log_b).len();
    let dels_c_before2 = rpc_deletes(&log_c).len();
    write_frame(&mut peer, &json!({ "op": "delete", "thread": tid2 })).unwrap();
    let del2 = read_reply(&mut peer);
    assert_eq!(del2["reply"], "deleted", "{del2}");
    assert!(
        del2["warning"].as_str().is_some(),
        "skipping removed instance should carry warning: {del2}"
    );
    assert_eq!(
        rpc_deletes(&log_b).len(),
        dels_b_before2 + 1,
        "must still delete retired session on B"
    );
    assert_eq!(
        rpc_deletes(&log_c).len(),
        dels_c_before2 + 1,
        "must still delete active session on C"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn mcp_search_of_another_harness_reuses_the_folders_models_and_efforts_after_restart() {
    let dir = TempDir::new();
    let caller = write_named_script(
        &dir.0,
        "caller.json",
        &json!({"turns":[{"steps":[{
            "kind":"mcp_call", "id":"lookup", "tool":"list_harnesses",
            "arguments":{"instance":"target","search":"Gemini Neon 8 High"},
            "reply":"{mcp_result}"
        }]}]}),
    );
    let target = write_named_script(
        &dir.0,
        "target.json",
        &json!({
            "models":[
                {"id":"gemini/other","name":"gemini/Other"},
                {"id":"gemini/neon-8","name":"gemini/Neon 8","efforts":["low","high"]}
            ],
            "default_model":"gemini/other",
            "turns":[]
        }),
    );
    let log = dir.0.join("target.jsonl");
    let settings = json!({"version":SETTINGS_VERSION,"instances":[
        acp_instance("caller", "Caller", &caller, None),
        acp_instance("target", "Target", &target, Some(&log))
    ]});
    for _ in 0..2 {
        let (_, mut lever) = start_with_settings(&dir.0, &settings, &[]);
        let mut peer = handshake(&lever.person);
        let (thread, turn) = send_req(
            &mut peer,
            &json!({"op":"send","instance":"caller","cwd":dir.0,"text":"Find a Model"}),
        );
        let text = text_of(&turn_events(&mut peer, &thread, turn));
        let result: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
        let instance = &result["instances"][0];
        assert_eq!(instance["id"], "target", "{result}");
        assert_eq!(instance["default_model"], "gemini/other");
        assert_eq!(instance["models"].as_array().unwrap().len(), 1);
        let model = &instance["models"][0];
        assert_eq!(model["id"], "gemini/neon-8");
        assert_eq!(model["efforts_known"], true);
        assert_eq!(model["efforts"][1]["id"], "high");
        assert!(!text.contains("target.json"));
        lever.signal(libc::SIGTERM);
        assert!(lever.wait().success());
        assert_eq!(stub_config_set(&log, "model"), ["gemini/neon-8"]);
        let sessions: Vec<_> = live_log_entries(&log)
            .into_iter()
            .filter(|entry| entry["method"] == "session/new")
            .map(|entry| entry["params"]["cwd"].clone())
            .collect();
        assert_eq!(sessions, [json!(dir.0), json!(dir.0)]);
        assert!(!rpc_methods(&log).iter().any(|method| method == "session/prompt"));
    }
}

#[test]
fn mcp_read_thread_and_list_threads_end_to_end() {
    let dir = TempDir::new();
    let script = write_named_script(
        &dir.0,
        "mcp.json",
        &json!({
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                {
                    "match": "Check manuscript",
                    "steps": [{ "kind": "text", "text": "Only in the book.\nA blue heron\nKeep this private." }]
                },
                {
                    "match": "Quote this",
                    "steps": [
                        { "kind": "text", "text": "[Manuscript](crowbar-thread://REPLACE_BOOK_ID)" },
                        { "kind": "mcp_call", "id": "book", "tool": "read_thread",
                          "arguments": { "thread_id": "REPLACE_BOOK_ID", "view": "activity", "turn": 1 },
                          "reply": "\nBOOK={mcp_result}" }
                    ]
                },
                {
                    "match": "Seed other thread",
                    "steps": [{ "kind": "text", "text": "Other thread answer zeta-99." }]
                },
                {
                    "match": "Seed turn 1",
                    "steps": [
                        { "kind": "act", "id": "act-1", "tool_kind": "read", "title": "Read Cargo.toml", "status": "completed", "content": "package = crowbar" },
                        { "kind": "text", "text": "ABCDEFGHIJKLMNOPQRSTUVWXYZ" }
                    ]
                },
                {
                    "match": "Inspect via MCP",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "m1",
                            "tool": "list_threads",
                            "arguments": {},
                            "reply": "LIST={mcp_result}"
                        },
                        {
                            "kind": "mcp_call",
                            "id": "m2",
                            "tool": "read_thread",
                            "arguments": { "view": "activity", "before_turn": 2, "limit": 1, "text_offset": 5, "max_chars": 6 },
                            "reply": "\nSELF={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "Read cross thread",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "m3",
                        "tool": "read_thread",
                        "arguments": { "thread_id": "REPLACE_OTHER_ID", "view": "messages" },
                        "reply": "CROSS={mcp_result}"
                    }]
                }
            ]
        }),
    );

    let log = dir.0.join("captured.jsonl");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [acp_instance("acp-a", "ACP A", &script, Some(&log))]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|i| i["id"] == "acp-a" && i["state"] == "ready"))
    });

    let book = dir.0.join("Manuscript");
    let code = dir.0.join("CrowbarOS");
    for path in [&book, &code] {
        std::fs::create_dir(path).unwrap();
        let opened = ask_lever(&mut peer, json!({"op":"open-project","path":path}));
        assert_eq!(opened["reply"], "project-saved", "{opened}");
    }
    let (book_tid, _) = send_req(
        &mut peer,
        &json!({"op":"send","cwd":book,"instance":"acp-a","text":"Check manuscript"}),
    );
    let _ = turn_events(&mut peer, &book_tid, 1);
    let (other_tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "cwd": code, "instance": "acp-a", "text": "Seed other thread" }),
    );
    assert_eq!(
        text_of(&turn_events(&mut peer, &other_tid, 1)),
        "Other thread answer zeta-99."
    );

    let updated_script = std::fs::read_to_string(&script)
        .unwrap()
        .replace("REPLACE_OTHER_ID", &other_tid)
        .replace("REPLACE_BOOK_ID", &book_tid);
    std::fs::write(&script, updated_script).unwrap();

    let (main_tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "cwd": code, "instance": "acp-a", "text": "Seed turn 1" }),
    );
    assert_eq!(
        text_of(&turn_events(&mut peer, &main_tid, 1)),
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
    );

    let mut drawer = handshake(&lever.surface);
    wait_until("folder recognition on all three threads", || {
        let list = ask_lever(&mut drawer, json!({"op":"list"}));
        list["threads"]
            .as_array()
            .is_some_and(|rows| rows.len() == 3 && rows.iter().all(|r| r["project"].is_string()))
    });
    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": main_tid, "text": "Inspect via MCP" }),
    );
    let ans2 = text_of(&turn_events(&mut peer, &main_tid, t2));
    assert!(
        ans2.contains(&other_tid) && ans2.contains(&main_tid),
        "list_threads must list both threads: {ans2}"
    );
    assert!(!ans2.contains(&book_tid) && !ans2.contains("Manuscript"), "{ans2}");
    assert!(
        ans2.contains("FGHIJK"),
        "text_offset=5, max_chars=6 must slice answer: {ans2}"
    );
    assert!(
        ans2.contains("Read Cargo.toml"),
        "activity view must include tool acts: {ans2}"
    );

    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": main_tid, "text": "Read cross thread" }),
    );
    let ans3 = text_of(&turn_events(&mut peer, &main_tid, t3));
    assert!(
        ans3.contains("Other thread answer zeta-99."),
        "cross-thread read_thread must return the other thread's turns: {ans3}"
    );

    let answer = ask_lever(
        &mut drawer,
        json!({"op":"read-text","thread":book_tid,"turn":1,"text":"answer","offset":0}),
    );
    let quote = answer["slice"].as_str().unwrap().lines().nth(1).unwrap();
    let message = format!("Quote this\n\n> {quote}");
    let (_, turn) = send_req(&mut peer, &json!({"op":"send","thread":main_tid,"text":message}));
    let response = text_of(&turn_events(&mut peer, &main_tid, turn));
    assert!(response.contains(&format!("crowbar-thread://{book_tid}")), "{response}");
    assert!(response.contains("BOOK=This thread is unavailable."), "{response}");
    let prompts = stub_prompts(&log);
    let selected = prompts.last().unwrap();
    assert!(selected.contains("> A blue heron"), "{selected}");
    for private in ["Only in the book.", "Keep this private.", "Check manuscript", &book_tid] {
        assert!(!selected.contains(private), "{selected}");
    }
    assert!(!response.contains(quote), "{response}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn queued_messages_stay_quiet_while_off_and_drain_on_rescue_or_reenable() {
    let dir = TempDir::new();
    let oc_a_dir = dir.0.join("oc-a");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                {
                    "match": "Hold turn",
                    "steps": [
                        { "kind": "ask", "id": "ask-1", "title": "confirm", "raw_input": { "command": "true" } },
                        { "kind": "text", "text": "Finished A1." }
                    ]
                },
                { "steps": [{ "kind": "text", "text": "Drained on A." }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Drained on B." }] }]
        }),
    );
    let oc_a_on = opencode_instance("oc-a", "OC A", &oc_a_dir, &script_a, None, None, json!({}));
    let mut oc_a_off = oc_a_on.clone();
    oc_a_off["enabled"] = json!(false);
    let cfg_on = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            oc_a_on,
            acp_instance("acp-b", "ACP B", &script_b, None)
        ]
    });
    let (settings_path, mut lever) = start_with_settings(&dir.0, &cfg_on, &[]);
    let mut peer = handshake(&lever.person);
    let mut other = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid1, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "mode": "ask-first", "text": "Hold turn" }),
    );
    let req1 = read_until(&mut peer, |f| f["event"] == "request" && f["thread"] == tid1)["request"]
        .as_str()
        .unwrap()
        .to_string();
    write_frame(&mut other, &json!({ "op": "send", "thread": tid1, "text": "Queued 1" })).unwrap();
    assert_eq!(read_reply(&mut other)["reply"], "queued");

    let (tid2, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "mode": "ask-first", "text": "Hold turn" }),
    );
    let req2 = read_until(&mut peer, |f| f["event"] == "request" && f["thread"] == tid2)["request"]
        .as_str()
        .unwrap()
        .to_string();
    write_frame(&mut other, &json!({ "op": "send", "thread": tid2, "text": "Queued 2" })).unwrap();
    assert_eq!(read_reply(&mut other)["reply"], "queued");

    let cfg_off = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            oc_a_off,
            acp_instance("acp-b", "ACP B", &script_b, None)
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg_off).unwrap());
    wait_for_instances(&mut other, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "off"))
    });

    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": tid1, "request": req1, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "ok");
    read_until(&mut peer, |f| f["event"] == "done" && f["thread"] == tid1);

    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": tid2, "request": req2, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "ok");
    read_until(&mut peer, |f| f["event"] == "done" && f["thread"] == tid2);

    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(resume(&mut other, &tid1)["turns"].as_array().unwrap().len(), 1);
    assert_eq!(resume(&mut other, &tid2)["turns"].as_array().unwrap().len(), 1);

    let rescued = set_model_req(&mut other, &tid1, Some("acp-b"), "b/m1");
    assert_eq!(rescued["reply"], "model-set", "{rescued}");
    wait_until("queued message drains onto B after rescue", || {
        let r = resume(&mut other, &tid1);
        r["turns"]
            .as_array()
            .is_some_and(|t| t.len() >= 2 && t[1]["state"] == "done")
    });
    let r1 = resume(&mut other, &tid1);
    assert_eq!(r1["session_instance"], "acp-b", "{r1}");
    assert_eq!(r1["turns"][1]["answer"], "Drained on B.", "{r1}");

    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg_on).unwrap());
    wait_for_instances(&mut other, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in"))
    });
    wait_until("queued message drains onto A after re-enable", || {
        let r = resume(&mut other, &tid2);
        r["turns"]
            .as_array()
            .is_some_and(|t| t.len() >= 2 && t[1]["state"] == "done")
    });
    assert_eq!(resume(&mut other, &tid2)["turns"][1]["answer"], "Drained on A.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn pending_move_set_model_preserves_explicit_mode_and_effort_and_never_touches_old_slot() {
    let dir = TempDir::new();
    let log_a = dir.0.join("a.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1", "efforts": ["low", "high"] }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "A1" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "modes": true,
            "models": [
                { "id": "b/m1", "name": "B 1", "efforts": ["low", "high"] },
                { "id": "b/m2", "name": "B 2", "efforts": ["low", "high"] }
            ],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "modes": true,
            "models": [{ "id": "c/m1", "name": "C 1", "efforts": ["low", "high"] }],
            "default_model": "c/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "C1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, Some(&log_a), None, json!({})),
            opencode_instance("oc-b", "OC B", &dir.0.join("oc-b"), &script_b, None, None, json!({})),
            opencode_instance("oc-c", "OC C", &dir.0.join("oc-c"), &script_c, None, None, json!({}))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().filter(|i| i["state"] == "signed-in").count() == 3)
    });

    for (inst, model) in [("oc-b", "b/m1"), ("oc-b", "b/m2"), ("oc-c", "c/m1")] {
        write_frame(&mut peer, &json!({ "op": "efforts", "instance": inst, "model": model })).unwrap();
        assert_eq!(read_reply(&mut peer)["reply"], "efforts");
    }

    let (tid, _) = send_req(
        &mut peer,
        &json!({
            "op": "send",
            "thread": null,
            "instance": "oc-a",
            "mode": "full-access",
            "effort": "high",
            "text": "Start full-access high"
        }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A1");

    let effort_sets_before = stub_config_set(&log_a, "effort").len();
    let mode_sets_before = stub_modes_set(&log_a).len();

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("oc-b"), "b/m1")["reply"],
        "model-set"
    );

    write_frame(&mut peer, &json!({ "op": "set-mode", "thread": tid, "mode": "plan" })).unwrap();
    let mode_reply = read_reply(&mut peer);
    assert_eq!(mode_reply["reply"], "mode-set", "{mode_reply}");
    assert_eq!(mode_reply["mode"], "plan", "{mode_reply}");

    write_frame(
        &mut peer,
        &json!({ "op": "set-effort", "thread": tid, "effort": "low" }),
    )
    .unwrap();
    let effort_reply = read_reply(&mut peer);
    assert_eq!(effort_reply["reply"], "effort-set", "{effort_reply}");
    assert_eq!(effort_reply["effort"], "low", "{effort_reply}");

    assert_eq!(
        stub_modes_set(&log_a).len(),
        mode_sets_before,
        "set-mode during pending move must not touch A's live slot"
    );
    assert_eq!(
        stub_config_set(&log_a, "effort").len(),
        effort_sets_before,
        "set-effort during pending move must not touch A's live slot"
    );

    let same_target = set_model_req(&mut peer, &tid, Some("oc-b"), "b/m2");
    assert_eq!(same_target["reply"], "model-set", "{same_target}");
    assert!(
        same_target.get("mode").is_none(),
        "switching model on pending target must never loosen mode: {same_target}"
    );
    let after_b2 = resume(&mut peer, &tid);
    assert_eq!(after_b2["mode"], "plan", "{after_b2}");
    assert_eq!(after_b2["effort"], "low", "{after_b2}");
    assert_eq!(after_b2["model"], "b/m2", "{after_b2}");

    let same_target_implicit = set_model_req(&mut peer, &tid, None, "b/m1");
    assert_eq!(same_target_implicit["reply"], "model-set", "{same_target_implicit}");
    let after_b1 = resume(&mut peer, &tid);
    assert_eq!(after_b1["mode"], "plan", "{after_b1}");
    assert_eq!(after_b1["effort"], "low", "{after_b1}");

    let retarget_c = set_model_req(&mut peer, &tid, Some("oc-c"), "c/m1");
    assert_eq!(retarget_c["reply"], "model-set", "{retarget_c}");
    assert!(
        retarget_c.get("mode").is_none(),
        "retargeting after explicit set-mode must never loosen back to pre_move_mode: {retarget_c}"
    );
    let after_c = resume(&mut peer, &tid);
    assert_eq!(after_c["mode"], "plan", "{after_c}");
    assert_eq!(after_c["effort"], "low", "{after_c}");

    let cancelled = set_model_req(&mut peer, &tid, Some("oc-a"), "a/m1");
    assert_eq!(cancelled["reply"], "model-set", "{cancelled}");
    assert_eq!(cancelled["mode"], "full-access", "{cancelled}");
    let after_cancel = resume(&mut peer, &tid);
    assert_eq!(after_cancel["mode"], "full-access", "{after_cancel}");
    assert_eq!(after_cancel["effort"], "high", "{after_cancel}");
    assert!(after_cancel.get("pending_move").is_none(), "{after_cancel}");

    let (tid2, _) = send_req(
        &mut peer,
        &json!({
            "op": "send",
            "thread": null,
            "instance": "oc-a",
            "mode": "full-access",
            "effort": "high",
            "text": "Start full-access high two"
        }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, 1)), "A1");
    assert_eq!(
        set_model_req(&mut peer, &tid2, Some("oc-b"), "b/m1")["reply"],
        "model-set"
    );
    write_frame(&mut peer, &json!({ "op": "set-mode", "thread": tid2, "mode": "plan" })).unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "mode-set");
    write_frame(
        &mut peer,
        &json!({ "op": "set-effort", "thread": tid2, "effort": "low" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "effort-set");

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid2, "instance": "oc-c", "text": "Retarget send to C" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, t2)), "C1");
    let after_send_c = resume(&mut peer, &tid2);
    assert_eq!(after_send_c["session_instance"], "oc-c", "{after_send_c}");
    assert_eq!(after_send_c["mode"], "plan", "{after_send_c}");
    assert_eq!(after_send_c["effort"], "low", "{after_send_c}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn pending_tightened_move_explicit_mode_on_set_model_and_send_clears_mode_changed_to() {
    let dir = TempDir::new();
    let claude_script = write_named_script(
        &dir.0,
        "claude.json",
        &json!({
            "rules": [{
                "contains": "Start",
                "steps": [{ "step": "text", "text": "Claude answer." }]
            }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "modes": true,
            "models": [
                { "id": "b/m1", "name": "B 1" },
                { "id": "b/m2", "name": "B 2" }
            ],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "OpenCode plan answer." }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            claude_instance("claude-a", "Claude A", &dir.0.join("claude-a"), &claude_script, None),
            opencode_instance("oc-b", "OC B", &dir.0.join("oc-b"), &script_b, None, None, json!({}))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    let mut watcher = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "claude-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "oc-b" && i["state"] == "signed-in")
        })
    });

    let (tid1, _) = send_req(
        &mut peer,
        &json!({
            "op": "send",
            "thread": null,
            "instance": "claude-a",
            "mode": "accept-edits",
            "cwd": dir.0.to_str().unwrap(),
            "text": "Start one"
        }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, 1)), "Claude answer.");

    let to_b1 = set_model_req(&mut peer, &tid1, Some("oc-b"), "b/m1");
    assert_eq!(to_b1["reply"], "model-set", "{to_b1}");
    assert_eq!(to_b1["mode"], "ask-first", "{to_b1}");
    assert_eq!(resume(&mut peer, &tid1)["pending_move"]["mode_changed_to"], "ask-first");

    write_frame(&mut peer, &json!({ "op": "set-mode", "thread": tid1, "mode": "plan" })).unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "mode-set");

    let to_b2 = set_model_req(&mut peer, &tid1, Some("oc-b"), "b/m2");
    assert_eq!(to_b2["reply"], "model-set", "{to_b2}");
    assert!(
        to_b2.get("mode").is_none(),
        "picking another model after explicit plan must not re-tighten to ask-first: {to_b2}"
    );
    let after_b2 = resume(&mut peer, &tid1);
    assert_eq!(after_b2["mode"], "plan", "{after_b2}");
    assert!(
        after_b2["pending_move"].get("mode_changed_to").is_none(),
        "mode_changed_to must remain cleared: {after_b2}"
    );

    let (tid2, _) = send_req(
        &mut peer,
        &json!({
            "op": "send",
            "thread": null,
            "instance": "claude-a",
            "mode": "accept-edits",
            "cwd": dir.0.to_str().unwrap(),
            "text": "Start two"
        }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, 1)), "Claude answer.");

    let to_b_tid2 = set_model_req(&mut peer, &tid2, Some("oc-b"), "b/m1");
    assert_eq!(to_b_tid2["reply"], "model-set", "{to_b_tid2}");
    assert_eq!(to_b_tid2["mode"], "ask-first", "{to_b_tid2}");
    assert_eq!(resume(&mut peer, &tid2)["pending_move"]["mode_changed_to"], "ask-first");

    write_frame(&mut watcher, &json!({ "op": "resume", "thread": tid2 })).unwrap();
    let _ = read_reply(&mut watcher);

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid2, "mode": "plan", "text": "Explicit plan on send" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, t2)), "OpenCode plan answer.");

    let moved_ev = read_until(&mut watcher, |f| f["event"] == "thread-moved" && f["thread"] == tid2);
    assert!(
        moved_ev.get("mode_changed_to").is_none(),
        "explicit mode on send must not emit mode_changed_to: {moved_ev}"
    );

    let after_send = resume(&mut peer, &tid2);
    assert_eq!(after_send["mode"], "plan", "{after_send}");
    assert_eq!(after_send["session_instance"], "oc-b", "{after_send}");
    assert!(
        after_send["moves"][0].get("mode_changed_to").is_none(),
        "committed move record must not mark explicit send mode as tightened: {after_send}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn refused_send_with_instance_leaves_sqlite_target_and_pending_move_untouched() {
    let dir = TempDir::new();
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "A1" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, None),
            {
                "id": "secret-acp",
                "kind": "acp",
                "name": "Secret ACP",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script_b.to_str().unwrap()],
                "sensitive_env": ["API_KEY"]
            }
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
                && arr.iter().any(|i| i["id"] == "secret-acp" && i["state"] == "locked")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Start on A" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A1");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let thread_row = |id: &str| -> (Option<String>, Option<String>, Option<String>) {
        db.query_row(
            "SELECT harness_instance, session_instance, pre_move_harness_name FROM threads WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };

    write_frame(
        &mut peer,
        &json!({
            "op": "send",
            "thread": tid,
            "instance": "acp-b",
            "text": "Bad attachment",
            "images": [{ "mime_type": "image/jpeg", "data_base64": "AAAA" }]
        }),
    )
    .unwrap();
    let bad_img = read_reply(&mut peer);
    assert_eq!(bad_img["reply"], "error", "{bad_img}");
    assert_eq!(bad_img["code"], "invalid-request", "{bad_img}");
    assert_eq!(thread_row(&tid), (Some("oc-a".into()), Some("oc-a".into()), None));
    assert!(resume(&mut peer, &tid).get("pending_move").is_none());

    write_frame(
        &mut peer,
        &json!({
            "op": "send",
            "thread": tid,
            "instance": "secret-acp",
            "text": "Locked keyring target"
        }),
    )
    .unwrap();
    let locked = read_reply(&mut peer);
    assert_eq!(locked["reply"], "error", "{locked}");
    assert_eq!(locked["code"], "locked", "{locked}");
    assert_eq!(thread_row(&tid), (Some("oc-a".into()), Some("oc-a".into()), None));
    assert!(resume(&mut peer, &tid).get("pending_move").is_none());

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("acp-b"), "b/m1")["reply"],
        "model-set"
    );
    assert_eq!(
        thread_row(&tid),
        (Some("acp-b".into()), Some("oc-a".into()), Some("OC A".into()))
    );

    write_frame(
        &mut peer,
        &json!({
            "op": "send",
            "thread": tid,
            "instance": "oc-a",
            "text": "Bad attachment cancel",
            "images": [{ "mime_type": "image/jpeg", "data_base64": "AAAA" }]
        }),
    )
    .unwrap();
    let bad_cancel = read_reply(&mut peer);
    assert_eq!(bad_cancel["reply"], "error", "{bad_cancel}");
    assert_eq!(bad_cancel["code"], "invalid-request", "{bad_cancel}");
    assert_eq!(
        thread_row(&tid),
        (Some("acp-b".into()), Some("oc-a".into()), Some("OC A".into()))
    );
    let still_pending = resume(&mut peer, &tid);
    assert_eq!(still_pending["instance"], "acp-b", "{still_pending}");
    assert_eq!(still_pending["pending_move"]["to_instance"], "acp-b", "{still_pending}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn session_start_mirror_effort_reconciles_uncached_model_before_background_probe_finishes() {
    let dir = TempDir::new();
    let log_b = dir.0.join("b.log");
    let log_c = dir.0.join("c.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1", "efforts": ["low", "high"] }],
            "default_model": "a/m1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "A1" }] },
                { "steps": [{ "kind": "text", "text": "A2" }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "modes": true,
            "new_session_delay_ms": 400,
            "models": [{ "id": "b/low-only", "name": "B Low", "efforts": ["low"] }],
            "default_model": "b/low-only",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "modes": true,
            "new_session_delay_ms": 400,
            "models": [{ "id": "c/no-efforts", "name": "C Plain" }],
            "default_model": "c/no-efforts",
            "turns": [{ "steps": [{ "kind": "text", "text": "C1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            opencode_instance("oc-b", "OC B", &dir.0.join("oc-b"), &script_b, Some(&log_b), None, json!({})),
            opencode_instance("oc-c", "OC C", &dir.0.join("oc-c"), &script_c, Some(&log_c), None, json!({}))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().filter(|i| i["state"] == "signed-in").count() == 3)
    });

    let (tid1, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "effort": "high", "text": "Start high one" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, 1)), "A1");

    assert_eq!(
        set_model_req(&mut peer, &tid1, Some("oc-b"), "b/low-only")["reply"],
        "model-set"
    );
    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid1, "text": "Start turn before probe finishes" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid1, t2)), "B1");

    let after_b = resume(&mut peer, &tid1);
    assert_eq!(
        after_b["effort"], "default",
        "session-start mirror_effort must reconcile unsupported tentative effort: {after_b}"
    );
    assert!(
        !stub_config_set(&log_b, "effort").iter().any(|e| e == "high"),
        "unsupported effort must never be sent to B: {:?}",
        stub_config_set(&log_b, "effort")
    );

    let (tid2, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "effort": "high", "text": "Start high two" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, 1)), "A1");

    let (_, t2_c) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid2, "instance": "oc-c", "text": "Move straight to C" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid2, t2_c)), "C1");

    let after_c = resume(&mut peer, &tid2);
    assert!(
        after_c.get("effort").is_none(),
        "session-start mirror_effort must clear effort when target offers none: {after_c}"
    );
    assert!(
        stub_config_set(&log_c, "effort").is_empty(),
        "model without efforts must not receive effort config option: {:?}",
        stub_config_set(&log_c, "effort")
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn zero_turn_thread_cross_instance_set_model_skips_pending_move_and_handoff() {
    let dir = TempDir::new();
    let log_b = dir.0.join("b.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "A1" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "modes": false,
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "First on B." }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    let mut watcher = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "INSERT INTO threads (id, title, cwd, harness_instance, session_instance, harness_name, model, mode, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, 100, 100)",
        rusqlite::params![
            "t-zero-wire",
            "Draft thread",
            dir.0.to_str().unwrap(),
            "oc-a",
            "OC A",
            "a/m1",
            "full-access"
        ],
    )
    .unwrap();
    drop(db);

    write_frame(&mut watcher, &json!({ "op": "resume", "thread": "t-zero-wire" })).unwrap();
    let initial = read_reply(&mut watcher);
    assert_eq!(initial["instance"], "oc-a", "{initial}");
    assert!(initial.get("session_instance").is_none(), "{initial}");

    let switched = set_model_req(&mut peer, "t-zero-wire", Some("acp-b"), "b/m1");
    assert_eq!(switched["reply"], "model-set", "{switched}");
    assert_eq!(switched["instance"], "acp-b", "{switched}");
    assert_eq!(switched["mode"], "ask-first", "{switched}");

    let after_switch = resume(&mut peer, "t-zero-wire");
    assert_eq!(after_switch["instance"], "acp-b", "{after_switch}");
    assert!(after_switch.get("session_instance").is_none(), "{after_switch}");
    assert!(after_switch.get("pending_move").is_none(), "{after_switch}");
    assert!(after_switch.get("moves").is_none(), "{after_switch}");

    let (_, t1) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": "t-zero-wire", "text": "First real turn" }),
    );
    assert_eq!(t1, 1);
    assert_eq!(text_of(&turn_events(&mut peer, "t-zero-wire", 1)), "First on B.");

    let mut watcher_events = Vec::new();
    loop {
        let ev = read_frame(&mut watcher).unwrap();
        let done = ev["event"] == "done" && ev["thread"] == "t-zero-wire" && ev["turn"] == 1;
        watcher_events.push(ev);
        if done {
            break;
        }
    }
    assert!(
        !watcher_events.iter().any(|e| e["event"] == "thread-moved"),
        "0-turn thread switch must not emit thread-moved: {watcher_events:?}"
    );

    let after_turn = resume(&mut peer, "t-zero-wire");
    assert_eq!(after_turn["instance"], "acp-b", "{after_turn}");
    assert_eq!(after_turn["session_instance"], "acp-b", "{after_turn}");
    assert!(after_turn.get("pending_move").is_none(), "{after_turn}");
    assert!(after_turn.get("moves").is_none(), "{after_turn}");

    let prompts_b = stub_prompts(&log_b);
    assert!(
        prompts_b.iter().any(|p| p.contains("First real turn")),
        "expected first turn prompt on B: {prompts_b:?}"
    );
    assert!(
        !prompts_b.iter().any(|p| p.contains("<thread-history>")),
        "0-turn thread switch must not inject <thread-history>: {prompts_b:?}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn unexpected_harness_exit_during_move_records_failed_move_and_recovers() {
    let dir = TempDir::new();
    let log_claude = dir.0.join("claude_crash.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Seed context on A." }] }]
        }),
    );
    let script_claude = write_named_script(
        &dir.0,
        "claude_crash.json",
        &json!({
            "rules": [
                {
                    "contains": "Continue after crash",
                    "steps": [{ "step": "text", "text": "Recovered after crash." }]
                },
                {
                    "contains": "Crash on B",
                    "steps": [{ "step": "exit_mid_turn", "code": 1 }]
                }
            ]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            claude_instance("claude-b", "Claude B", &dir.0.join("claude-b"), &script_claude, Some(&log_claude))
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    let mut watcher = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "claude-b" && i["state"] == "signed-in")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Start on A" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "Seed context on A.");

    write_frame(&mut watcher, &json!({ "op": "resume", "thread": tid })).unwrap();
    let _ = read_reply(&mut watcher);

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "instance": "claude-b", "text": "Crash on B" }),
    );
    let evs2 = turn_events(&mut peer, &tid, t2);
    assert_eq!(evs2.last().unwrap()["event"], "interrupted", "{evs2:?}");

    let moved_failed = read_until(&mut watcher, |f| {
        f["event"] == "thread-moved" && f["thread"] == tid && f["failed"] == true
    });
    assert!(moved_failed["error"].as_str().is_some(), "{moved_failed}");
    let after_crash = resume(&mut peer, &tid);
    assert_eq!(after_crash["moves"][0]["failed"], true, "{after_crash}");

    let (_, t3) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "text": "Continue after crash" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t3)), "Recovered after crash.");
    let after_recover = resume(&mut peer, &tid);
    assert!(
        after_recover["moves"][0].get("failed").is_none(),
        "successful retry must clear failed move status: {after_recover}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn send_with_instance_rescues_idle_thread_with_stuck_queued_messages_in_fifo_order() {
    let dir = TempDir::new();
    let log_b = dir.0.join("b.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                {
                    "match": "Turn 1 on A",
                    "steps": [
                        { "kind": "ask", "id": "ask-1", "title": "Hold turn", "raw_input": { "command": "true" } },
                        { "kind": "text", "text": "Working on A." }
                    ]
                }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "B handled first." }] },
                { "steps": [{ "kind": "text", "text": "B handled second." }] }
            ]
        }),
    );
    let cfg_both = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, Some(&log_b))
        ]
    });
    let (settings_path, mut lever) = start_with_settings(&dir.0, &cfg_both, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "mode": "ask-first", "text": "Turn 1 on A" }),
    );
    let req_ev = read_until(&mut peer, |f| f["event"] == "request" && f["thread"] == tid);
    let req_id = req_ev["request"].as_str().unwrap().to_string();

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "text": "First queued message" }),
    )
    .unwrap();
    let q1 = read_reply(&mut peer);
    assert_eq!(q1["reply"], "queued", "{q1}");

    let mut oc_a_off = opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({}));
    oc_a_off["enabled"] = json!(false);
    let cfg_a_off = json!({
        "version": SETTINGS_VERSION,
        "instances": [oc_a_off, acp_instance("acp-b", "ACP B", &script_b, Some(&log_b))]
    });
    write_atomic(&settings_path, cfg_a_off.to_string().as_bytes());
    wait_for_instances(&mut peer, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "off"))
    });

    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": tid, "request": req_id, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "ok");
    read_until(&mut peer, |f| {
        f["event"] == "done" && f["thread"] == tid && f["turn"] == 1
    });

    write_frame(
        &mut peer,
        &json!({
            "op": "send",
            "thread": tid,
            "instance": "acp-b",
            "model": "b/m1",
            "text": "Second rescue message"
        }),
    )
    .unwrap();
    let rescue_reply = read_reply(&mut peer);
    assert_eq!(
        rescue_reply["reply"], "queued",
        "Send with instance on idle thread with stuck queue must rescue and enqueue in FIFO order: {rescue_reply}"
    );

    assert_eq!(text_of(&turn_events(&mut peer, &tid, 2)), "B handled first.");
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 3)), "B handled second.");

    let prompts_b = stub_prompts(&log_b);
    assert_eq!(prompts_b.len(), 2, "{prompts_b:?}");
    assert!(prompts_b[0].contains("First queued message"), "{}", prompts_b[0]);
    assert!(prompts_b[0].contains("<thread-history>"), "{}", prompts_b[0]);
    assert!(prompts_b[1].contains("Second rescue message"), "{}", prompts_b[1]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn repointing_instance_preserves_persisted_session_continuation_key() {
    let dir = TempDir::new();
    let store_x = dir.0.join("store-x");
    let store_y = dir.0.join("store-y");
    let log_a = dir.0.join("a.log");
    let log_b = dir.0.join("b.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "models": [{ "id": "shared/m1", "name": "Shared 1" }],
            "default_model": "shared/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Store X turn 1." }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "shared/m1", "name": "Shared 1" }],
            "default_model": "shared/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "Store X turn 2 via B." }] }]
        }),
    );
    let cfg_initial = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &store_x, &script_a, Some(&log_a), None, json!({})),
            opencode_instance("oc-b", "OC B", &store_x, &script_b, Some(&log_b), None, json!({}))
        ]
    });
    let (settings_path, mut lever) = start_with_settings(&dir.0, &cfg_initial, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "oc-b" && i["state"] == "signed-in")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "First on X" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "Store X turn 1.");

    let cfg_repointed = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &store_y, &script_a, Some(&log_a), None, json!({})),
            opencode_instance("oc-b", "OC B", &store_x, &script_b, Some(&log_b), None, json!({}))
        ]
    });
    write_atomic(&settings_path, cfg_repointed.to_string().as_bytes());
    std::thread::sleep(std::time::Duration::from_millis(250));
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "oc-b" && i["state"] == "signed-in")
        })
    });

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "instance": "oc-b", "text": "Continue on X via B" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t2)), "Store X turn 2 via B.");

    let loads_b = rpc_loads(&log_b);
    assert!(
        !loads_b.is_empty(),
        "repointing A to store Y must not break shared-store resume on B (store X): {loads_b:?}"
    );
    let prompts_b = stub_prompts(&log_b);
    assert!(
        !prompts_b.iter().any(|p| p.contains("<thread-history>")),
        "shared-store resume must not inject <thread-history>: {prompts_b:?}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn send_with_invalid_cached_model_refuses_without_retiring_source_and_updates_last_pick_effort() {
    let dir = TempDir::new();
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "models": [{ "id": "a/m1", "name": "A 1", "efforts": ["low", "high"] }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "A1" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, None)
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    write_frame(&mut peer, &json!({ "op": "models", "instance": "acp-b" })).unwrap();
    let models_b = read_reply(&mut peer);
    assert_eq!(models_b["reply"], "models", "{models_b}");

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "effort": "high", "text": "Start on A" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A1");

    write_frame(
        &mut peer,
        &json!({
            "op": "send",
            "thread": tid,
            "instance": "acp-b",
            "model": "b/does-not-exist",
            "text": "Should fail"
        }),
    )
    .unwrap();
    let bad = read_reply(&mut peer);
    assert_eq!(bad["reply"], "error", "{bad}");
    assert_eq!(bad["code"], "invalid-model", "{bad}");

    let after_bad = resume(&mut peer, &tid);
    assert_eq!(after_bad["instance"], "oc-a", "{after_bad}");
    assert_eq!(after_bad["effort"], "high", "{after_bad}");
    assert_eq!(after_bad["session_instance"], "oc-a", "{after_bad}");
    assert!(after_bad.get("pending_move").is_none(), "{after_bad}");

    let (_, t2) = send_req(
        &mut peer,
        &json!({
            "op": "send",
            "thread": tid,
            "instance": "acp-b",
            "model": "b/m1",
            "text": "Move to B"
        }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t2)), "B1");

    write_frame(&mut peer, &json!({ "op": "instances" })).unwrap();
    let snap = read_reply(&mut peer);
    assert_eq!(snap["last_pick"]["instance"], "acp-b", "{snap}");
    assert_eq!(snap["last_pick"]["model"], "b/m1", "{snap}");
    assert!(
        snap["last_pick"].get("effort").is_none() || snap["last_pick"]["effort"].is_null(),
        "moving via Send onto an instance that clears effort must clear last_pick.effort: {snap}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn stop_during_move_session_startup_preserves_old_session_id() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let hold_flag = dir.0.join("b_hold");
    let marker = dir.0.join("b_session_started");
    let release = dir.0.join("b_release");
    let log_a = dir.0.join("a.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                { "match": "First on A", "steps": [{ "kind": "text", "text": "A1" }] },
                { "match": "Back on A", "steps": [{ "kind": "text", "text": "A2 resumed" }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let slow_wrapper = dir.0.join("slow-b.py");
    let py_source = [
        "#!/usr/bin/python3",
        "import os, subprocess, sys, threading, time",
        &format!(
            "proc = subprocess.Popen([{:?}, '--script', {:?}] + sys.argv[1:], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)",
            stub_bin(),
            script_b.to_str().unwrap(),
        ),
        "def pump_out():",
        "    for line in proc.stdout:",
        "        sys.stdout.write(line)",
        "        sys.stdout.flush()",
        "t = threading.Thread(target=pump_out, daemon=True)",
        "t.start()",
        "for line in sys.stdin:",
        &format!(
            "    if '\"session/new\"' in line and os.path.exists({:?}):",
            hold_flag.to_str().unwrap(),
        ),
        &format!("        open({:?}, 'w').close()", marker.to_str().unwrap()),
        "        for _ in range(100):",
        &format!(
            "            if os.path.exists({:?}):",
            release.to_str().unwrap(),
        ),
        "                break",
        "            time.sleep(0.05)",
        "    proc.stdin.write(line)",
        "    proc.stdin.flush()",
        "proc.stdin.close()",
        "proc.wait()",
        "t.join(timeout=1)",
    ]
    .join("\n");
    std::fs::write(&slow_wrapper, py_source).unwrap();
    let mut perms = std::fs::metadata(&slow_wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&slow_wrapper, perms).unwrap();

    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, Some(&log_a), None, json!({})),
            {
                "id": "acp-b",
                "kind": "acp",
                "name": "ACP B",
                "accent": "#49D7E8",
                "enabled": true,
                "program": "/usr/bin/python3",
                "args": ["-u", slow_wrapper.to_str().unwrap()]
            }
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "First on A" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A1");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let original_sid: String = db
        .query_row("SELECT harness_session_id FROM threads WHERE id = ?1", [&tid], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!original_sid.is_empty());

    let to_b = set_model_req(&mut peer, &tid, Some("acp-b"), "b/m1");
    assert_eq!(to_b["reply"], "model-set", "{to_b}");

    std::fs::write(&hold_flag, b"1").unwrap();
    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "text": "Start move then stop" }),
    );
    wait_until("B session/new in flight", || marker.exists());

    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid, "turn": t2 })).unwrap();
    assert_eq!(read_reply(&mut peer)["reply"], "ok");
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == tid);

    std::fs::write(&release, b"go").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(150));

    let (sess_inst, sess_id): (Option<String>, Option<String>) = db
        .query_row(
            "SELECT session_instance, harness_session_id FROM threads WHERE id = ?1",
            [&tid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(sess_inst.as_deref(), Some("oc-a"));
    assert_eq!(
        sess_id.as_deref(),
        Some(original_sid.as_str()),
        "stopping a move during B's session startup must not overwrite A's session ID"
    );

    let back_to_a = set_model_req(&mut peer, &tid, Some("oc-a"), "a/m1");
    assert_eq!(back_to_a["reply"], "model-set", "{back_to_a}");
    let (_, t3) = send_req(&mut peer, &json!({ "op": "send", "thread": tid, "text": "Back on A" }));
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t3)), "A2 resumed");
    assert!(
        rpc_loads(&log_a).iter().any(|sid| sid == &original_sid),
        "cancelling back to A after stopped move startup must resume A's original session {original_sid}: {:?}",
        rpc_loads(&log_a)
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn pre_commit_move_failure_stays_failed_after_later_successful_move_and_handoff() {
    let dir = TempDir::new();
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "A1" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "new_session_error": { "code": -32000, "message": "B failed to open session" },
            "turns": []
        }),
    );
    let script_c = write_named_script(
        &dir.0,
        "c.json",
        &json!({
            "models": [{ "id": "c/m1", "name": "C 1" }],
            "default_model": "c/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "C1 after handoff" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, None),
            acp_instance("acp-c", "ACP C", &script_c, None)
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
                && arr.iter().any(|i| i["id"] == "acp-c" && i["state"] == "ready")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "First on A" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A1");

    let (_, t2) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": tid, "instance": "acp-b", "text": "Try B" }),
    );
    let evs2 = turn_events(&mut peer, &tid, t2);
    assert!(
        evs2.iter().any(|e| e["event"] == "failed"),
        "expected turn 2 on failing B to fail: {evs2:?}"
    );
    let after_fail = resume(&mut peer, &tid);
    assert_eq!(after_fail["session_instance"], "oc-a", "{after_fail}");
    let moves_after_fail = after_fail["moves"].as_array().unwrap();
    assert_eq!(moves_after_fail.len(), 1, "{after_fail}");
    assert_eq!(moves_after_fail[0]["turn"], 2);
    assert_eq!(moves_after_fail[0]["to_instance"], "acp-b");
    assert_eq!(moves_after_fail[0]["failed"], true);

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("acp-c"), "c/m1")["reply"],
        "model-set"
    );
    let (_, t3) = send_req(&mut peer, &json!({ "op": "send", "thread": tid, "text": "Move to C" }));
    assert_eq!(text_of(&turn_events(&mut peer, &tid, t3)), "C1 after handoff");

    let after_c = resume(&mut peer, &tid);
    assert_eq!(after_c["session_instance"], "acp-c", "{after_c}");
    let moves_after_c = after_c["moves"].as_array().unwrap();
    assert_eq!(moves_after_c.len(), 2, "{after_c}");
    assert_eq!(moves_after_c[0]["turn"], 2);
    assert_eq!(moves_after_c[0]["to_instance"], "acp-b");
    assert_eq!(
        moves_after_c[0]["failed"], true,
        "a later successful handoff on C must not flip the earlier failed A->B move to succeeded: {after_c}"
    );
    assert_eq!(moves_after_c[1]["turn"], 3);
    assert_eq!(moves_after_c[1]["to_instance"], "acp-c");
    assert!(
        moves_after_c[1].get("failed").is_none() || moves_after_c[1]["failed"] == false,
        "turn 3 move to C should be succeeded: {after_c}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn queued_rescue_rejects_once_use_share_atomically_and_cancel_honors_explicit_mode() {
    let dir = TempDir::new();
    let oc_a_dir = dir.0.join("oc-a");
    let log_a = dir.0.join("a.log");
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "modes": true,
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "turns": [
                {
                    "match": "Hold on A",
                    "steps": [
                        { "kind": "ask", "id": "ask-1", "title": "confirm", "raw_input": { "command": "true" } },
                        { "kind": "text", "text": "A1 done" }
                    ]
                },
                { "match": "Queued 1", "steps": [{ "kind": "text", "text": "Drained Q1 on A" }] },
                { "match": "Cancel with ask-first", "steps": [{ "kind": "text", "text": "Drained cancel on A" }] }
            ]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "modes": false,
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let oc_a_on = opencode_instance("oc-a", "OC A", &oc_a_dir, &script_a, Some(&log_a), None, json!({}));
    let mut oc_a_off = oc_a_on.clone();
    oc_a_off["enabled"] = json!(false);
    let acp_b_on = acp_instance("acp-b", "ACP B", &script_b, None);
    let mut acp_b_off = acp_b_on.clone();
    acp_b_off["enabled"] = json!(false);

    let cfg_on = json!({
        "version": SETTINGS_VERSION,
        "instances": [oc_a_on.clone(), acp_b_on.clone()]
    });
    let (settings_path, mut lever) = start_with_settings(&dir.0, &cfg_on, &[]);
    let mut person = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    wait_for_instances(&mut person, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid1, _) = send_req(
        &mut person,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "mode": "ask-first", "text": "Hold on A" }),
    );
    let req1 = read_until(&mut person, |f| f["event"] == "request" && f["thread"] == tid1)["request"]
        .as_str()
        .unwrap()
        .to_string();
    write_frame(
        &mut surface,
        &json!({ "op": "send", "thread": tid1, "text": "Queued 1" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut surface)["reply"], "queued");

    let cfg_a_off = json!({
        "version": SETTINGS_VERSION,
        "instances": [oc_a_off, acp_b_on]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg_a_off).unwrap());
    wait_for_instances(&mut surface, |r| {
        r["instances"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "off"))
    });
    write_frame(
        &mut person,
        &json!({ "op": "answer", "thread": tid1, "request": req1, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut person)["reply"], "ok");
    read_until(&mut person, |f| f["event"] == "done" && f["thread"] == tid1);

    write_frame(
        &mut surface,
        &json!({
            "op": "send",
            "thread": tid1,
            "instance": "acp-b",
            "text": "Rescue with once share",
            "shares": [{ "kind": "use_window", "target": "0x2", "scope": "once" }]
        }),
    )
    .unwrap();
    let refused = read_reply(&mut surface);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(refused["code"], "working", "{refused}");

    std::thread::sleep(Duration::from_millis(150));
    let still_a = resume(&mut surface, &tid1);
    assert_eq!(
        still_a["instance"], "oc-a",
        "refused once-share queued rescue must not mutate target instance: {still_a}"
    );
    assert_eq!(still_a["session_instance"], "oc-a", "{still_a}");
    assert!(still_a.get("pending_move").is_none(), "{still_a}");
    assert_eq!(still_a["turns"].as_array().unwrap().len(), 1, "{still_a}");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "UPDATE threads SET harness_instance = 'acp-b', harness_name = 'ACP B', mode = 'ask-first', \
         pre_move_harness_name = 'OC A', pre_move_mode = 'full-access', pending_mode_tightened = 1 \
         WHERE id = ?1",
        [&tid1],
    )
    .unwrap();

    let cfg_b_off = json!({
        "version": SETTINGS_VERSION,
        "instances": [oc_a_on, acp_b_off]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg_b_off).unwrap());
    wait_for_instances(&mut surface, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "off")
        })
    });

    write_frame(
        &mut surface,
        &json!({
            "op": "send",
            "thread": tid1,
            "instance": "oc-a",
            "mode": "ask-first",
            "text": "Cancel with ask-first"
        }),
    )
    .unwrap();
    let cancel_reply = read_reply(&mut surface);
    assert_eq!(cancel_reply["reply"], "queued", "{cancel_reply}");

    wait_until("queued messages drain on A after cancel with explicit mode", || {
        let r = resume(&mut surface, &tid1);
        r["turns"]
            .as_array()
            .is_some_and(|t| t.len() >= 3 && t[2]["state"] == "done")
    });
    let after_cancel = resume(&mut surface, &tid1);
    assert_eq!(
        after_cancel["mode"], "ask-first",
        "cancelling a pending move on a queued thread with explicit mode must honor ask-first rather than restoring full-access: {after_cancel}"
    );
    assert_eq!(after_cancel["turns"][1]["mode"], "ask-first", "{after_cancel}");
    assert_eq!(after_cancel["turns"][2]["mode"], "ask-first", "{after_cancel}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn commands_during_pending_move_return_target_instance_commands_and_cancel_restores_source() {
    let dir = TempDir::new();
    let script_a = write_named_script(
        &dir.0,
        "a.json",
        &json!({
            "models": [{ "id": "a/m1", "name": "A 1" }],
            "default_model": "a/m1",
            "commands": [{ "name": "compact", "description": "Compact on A" }],
            "turns": [{ "steps": [{ "kind": "text", "text": "A1" }] }]
        }),
    );
    let script_b = write_named_script(
        &dir.0,
        "b.json",
        &json!({
            "models": [{ "id": "b/m1", "name": "B 1" }],
            "default_model": "b/m1",
            "commands": [{ "name": "review", "description": "Review on B" }],
            "turns": [{ "steps": [{ "kind": "text", "text": "B1" }] }]
        }),
    );
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            opencode_instance("oc-a", "OC A", &dir.0.join("oc-a"), &script_a, None, None, json!({})),
            acp_instance("acp-b", "ACP B", &script_b, None)
        ]
    });
    let (_, mut lever) = start_with_settings(&dir.0, &cfg, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "oc-a" && i["state"] == "signed-in")
                && arr.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });

    let (tid, _) = send_req(
        &mut peer,
        &json!({ "op": "send", "thread": null, "instance": "oc-a", "text": "Hello on A" }),
    );
    assert_eq!(text_of(&turn_events(&mut peer, &tid, 1)), "A1");

    write_frame(&mut peer, &json!({ "op": "commands", "thread": tid })).unwrap();
    let cmds_a = read_reply(&mut peer);
    assert_eq!(cmds_a["instance"], "oc-a", "{cmds_a}");
    assert_eq!(cmds_a["commands"][0]["name"], "compact", "{cmds_a}");

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("acp-b"), "b/m1")["reply"],
        "model-set"
    );

    write_frame(&mut peer, &json!({ "op": "commands", "thread": tid })).unwrap();
    let cmds_b = read_reply(&mut peer);
    assert_eq!(cmds_b["instance"], "acp-b", "{cmds_b}");
    let names_b: Vec<&str> = cmds_b["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(
        !names_b.contains(&"compact"),
        "pending move to B must not return A's thread commands under B: {cmds_b}"
    );
    assert!(
        names_b.contains(&"review"),
        "pending move to B should return B's instance commands: {cmds_b}"
    );

    assert_eq!(
        set_model_req(&mut peer, &tid, Some("oc-a"), "a/m1")["reply"],
        "model-set"
    );
    write_frame(&mut peer, &json!({ "op": "commands", "thread": tid })).unwrap();
    let cmds_back = read_reply(&mut peer);
    assert_eq!(cmds_back["instance"], "oc-a", "{cmds_back}");
    assert_eq!(cmds_back["commands"][0]["name"], "compact", "{cmds_back}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn opencode_and_named_acp_sessions_search_across_projects_and_read_in_the_same_turn() {
    for open_code in [false, true] {
        let dir = TempDir::new();
        let steps = json!([
            {"kind":"mcp_call","id":"find","tool":"list_threads","arguments":{"search":"ochre"},"send_meta_session":true,"reply":"PAGE={mcp_result}"},
            {"kind":"mcp_call","id":"read","tool":"read_thread","arguments":{"thread_id":"t-atlas"},"send_meta_session":true,"reply":"\nREAD={mcp_result}"}
        ]);
        let modes = if open_code {
            json!(["build", "plan"])
        } else {
            json!(["ask-first", "full-access"])
        };
        let script = write_named_script(
            &dir.0,
            "history.json",
            &json!({
                "models":[{"id":"a/m1","name":"A 1"}], "default_model":"a/m1", "modes":true,"mode_values":modes,
                "turns":[{"match":"Find a decision","steps":steps}]
            }),
        );
        let instance = if open_code {
            opencode_instance(
                "fixture",
                "OpenCode",
                &dir.0.join("account"),
                &script,
                None,
                None,
                json!({}),
            )
        } else {
            acp_instance("fixture", "ACP", &script, None)
        };
        let (_, lever) = start_with_settings(&dir.0, &json!({"version":SETTINGS_VERSION,"instances":[instance]}), &[]);
        let mut peer = handshake(&lever.person);
        wait_for_instances(&mut peer, |r| {
            r["instances"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|i| i["id"] == "fixture" && matches!(i["state"].as_str(), Some("ready" | "signed-in")))
            })
        });
        search_target(&lever);
        let work = dir.0.join("Book");
        std::fs::create_dir(&work).unwrap();
        let project = ask_lever(&mut peer, json!({"op":"open-project","path":work}));
        let (thread, turn) = send_req(
            &mut peer,
            &json!({"op":"send","instance":"fixture","cwd":work,"project":project["project"],"mode":"full-access","text":"Find a decision"}),
        );
        let events = turn_events(&mut peer, &thread, turn);
        assert_eq!(
            events.last().unwrap()["event"],
            "done",
            "OpenCode {open_code}: {events:?}"
        );
        let text = text_of(&events);
        assert!(
            text.contains("Where was the ochre bridge?") && text.contains("We chose the north bank."),
            "OpenCode {open_code}: {text}"
        );
        assert_eq!(
            resume(&mut peer, &thread)["turns"][0]["requests"][0]["choice"]["chosen"]["thread_id"],
            "t-atlas"
        );
    }
}

#[test]
fn command_lookup_a_cold_acp_move_waits_for_the_new_sessions_command_report() {
    for retry in [false, true] {
        let (dir, mut lever, peer, thread, log) = move_with_commands(retry, retry, None);
        drop(peer);
        lever.kill_and_wait();
        let lever = RunningLever::start_raw(
            &dir.0,
            my_uid(),
            my_uid(),
            &["--settings".into(), dir.0.join("lever.json").to_str().unwrap().into()],
            &[],
        );
        let mut peer = handshake(&lever.person);
        let command = "  Please run /review src/main.rs  ";
        let (_, turn) = send_req(&mut peer, &json!({"op":"send","thread":thread,"text":command}));
        assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Reviewed.");
        write_frame(&mut peer, &json!({"op":"commands","thread":thread})).unwrap();
        let offered = read_reply(&mut peer);
        assert!(
            offered["commands"]
                .as_array()
                .unwrap()
                .iter()
                .any(|cmd| cmd["name"] == "review"),
            "{offered}"
        );
        let messages = stub_prompts(&log);
        assert_eq!(messages[0], command, "retry={retry}");
        let (_, turn) = send_req(&mut peer, &json!({"op":"send","thread":thread,"text":"Continue"}));
        assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Continued.");
        let messages = stub_prompts(&log);
        assert!(
            messages[1].contains("<thread-history>") && messages[1].contains("Save the introduction."),
            "{messages:?}"
        );
        assert_eq!(rpc_loads(&log).len(), usize::from(retry));
    }
}

#[test]
fn command_lookup_words_in_a_quote_or_its_comment_leave_history_with_the_draft() {
    for text in [
        "> Please /review before lunch\n\nContinue the introduction.",
        "> Last paragraph\n\nPlease /review before lunch\n\nContinue the introduction.",
    ] {
        let (_dir, _lever, mut peer, thread, log) = move_with_commands(false, false, None);
        write_frame(&mut peer, &json!({"op":"commands","thread":thread})).unwrap();
        assert_eq!(read_reply(&mut peer)["commands"][0]["name"], "review");
        let (_, turn) = send_req(
            &mut peer,
            &json!({"op":"send","thread":thread,"text":text,"has_quotes":true}),
        );
        assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Reviewed.");
        let messages = stub_prompts(&log);
        assert_eq!(messages.len(), 1);
        assert!(
            messages[0].contains("<thread-history>") && messages[0].contains("Save the introduction."),
            "{messages:?}"
        );
        assert!(messages[0].ends_with(text), "{messages:?}");
        assert_eq!(resume(&mut peer, &thread)["turns"][1]["message"], text);
    }
}

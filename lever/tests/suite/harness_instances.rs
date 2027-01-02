//! End-to-end subprocess tests for Lever's harness instances settings file,
//! live watching, probing, multi-instance concurrency, refusals, and restart
//! persistence (issue #628).

mod full_access;
mod unanswered;
mod workers;

use crate::common;

use common::*;
use crowbar_lever::settings::SETTINGS_VERSION;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

/// The next reply on a connection. What a thread the connection follows says
/// meanwhile, such as that a Model has written its title, is passed over.
fn read_reply(peer: &mut std::os::unix::net::UnixStream) -> Value {
    read_until(peer, |frame| frame.get("reply").is_some())
}

fn wait_for_instances(peer: &mut std::os::unix::net::UnixStream, mut pred: impl FnMut(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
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
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn find_instance<'a>(reply: &'a Value, id: &str) -> &'a Value {
    reply["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("instance {id:?} missing from {reply}"))
}

fn write_atomic(path: &Path, body: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

fn wait_for_request(peer: &mut std::os::unix::net::UnixStream, thread: &str) -> String {
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    loop {
        let f = read_frame(peer).unwrap();
        assert_ne!(f["event"], "failed", "turn failed while waiting for request: {f}");
        assert_ne!(f["event"], "done", "turn finished before emitting request: {f}");
        if f["event"] == "request" && f["thread"] == thread {
            return f["request"].as_str().unwrap().to_string();
        }
    }
}

#[test]
fn concurrent_stub_harnesses_keep_one_log_line_per_message() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({}));
    let log = dir.0.join("stub.log");
    let mut children = Vec::new();
    for writer in 0..4 {
        let input = dir.0.join(format!("input-{writer}"));
        let messages: String = (0..500).map(|i| format!("{{\"id\":{}}}\n", writer * 500 + i)).collect();
        std::fs::write(&input, messages).unwrap();
        children.push(
            std::process::Command::new(stub_bin())
                .arg("--script")
                .arg(&script)
                .arg("--log")
                .arg(&log)
                .stdin(std::fs::File::open(input).unwrap())
                .spawn()
                .unwrap(),
        );
    }
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let mut ids: Vec<_> = std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["id"].as_u64().unwrap())
        .collect();
    ids.sort_unstable();
    assert!(ids.into_iter().eq(0..2000));
}

#[test]
fn an_instance_update_can_require_the_same_revision_the_person_confirmed() {
    let dir = TempDir::new();
    let settings_path = dir.0.join("cfg/crowbaros/lever.json");
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);
    let mut other = handshake(&lever.person);
    let id = "builtin-antigravity";
    let snapshot = ask_lever(&mut person, json!({"op":"instances"}));
    let original = find_instance(&snapshot, id);
    let check = json!({"op":"instance-revision","instance":original});
    let confirmed = ask_lever(&mut person, check.clone());
    assert_eq!(confirmed["reply"], "instance-revision");
    let mut installed = original.clone();
    installed["program"] = json!("~/.local/bin/agy");
    installed["enabled"] = json!(true);
    let mut request = json!({"op": "update-instance-if-unchanged", "instance": installed});
    assert_eq!(ask_lever(&mut person, request.clone())["code"], "invalid-request");
    request["revision"] = confirmed["revision"].clone();

    let mut edited = original.clone();
    edited["enabled"] = json!(true);
    let update = |instance: &Value| json!({"op":"update-instance", "instance":instance});
    assert_eq!(ask_lever(&mut other, update(&edited))["reply"], "instance");
    assert_eq!(ask_lever(&mut person, check.clone())["code"], "refused");
    assert_eq!(ask_lever(&mut other, update(original))["reply"], "instance");
    let saved = std::fs::read(&settings_path).unwrap();
    assert_eq!(ask_lever(&mut person, request.clone())["code"], "refused");
    assert_eq!(std::fs::read(&settings_path).unwrap(), saved);

    let confirmed = ask_lever(&mut person, check.clone());
    assert_ne!(confirmed["revision"], request["revision"]);
    request["revision"] = confirmed["revision"].clone();
    edited["program"] = json!("/opt/tools/agy");
    assert_eq!(ask_lever(&mut other, update(&edited))["reply"], "instance");
    assert_eq!(ask_lever(&mut person, request.clone())["code"], "refused");
    let snapshot = ask_lever(&mut person, json!({"op":"instances"}));
    assert_eq!(find_instance(&snapshot, id)["program"], "/opt/tools/agy");

    assert_eq!(ask_lever(&mut other, update(original))["reply"], "instance");
    request["revision"] = ask_lever(&mut person, check)["revision"].clone();
    let mut unrelated = find_instance(&snapshot, "claude-code").clone();
    unrelated["name"] = json!("Other");
    assert_eq!(ask_lever(&mut other, update(&unrelated))["reply"], "instance");
    let reply = ask_lever(&mut person, request.clone());
    assert_eq!(reply["reply"], "instance", "{reply}");
    assert_eq!(reply["instance"]["program"], "~/.local/bin/agy");
    assert_eq!(reply["instance"]["enabled"], true);
    assert_eq!(ask_lever(&mut person, request)["code"], "refused");
    let snapshot = ask_lever(&mut person, json!({"op":"instances"}));
    assert_eq!(find_instance(&snapshot, "claude-code")["name"], "Other");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_moved_settings_file_explains_recovery_and_retains_the_project_limits() {
    let dir = TempDir::new();
    let path = dir.0.join("private-config/lever.json");
    let backup = path.with_extension("bak");
    let rules = json!([{"folder":dir.0,"allowed":[]}]);
    let settings = json!({"version":SETTINGS_VERSION,"instances":[],"project_delegation":rules});
    write_atomic(&path, &serde_json::to_vec(&settings).unwrap());
    let extra = ["--settings".into(), path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let snapshot = ask_lever(&mut person, json!({"op":"instances"}));
    assert_eq!(snapshot["project_delegation"], rules, "{snapshot}");
    std::fs::rename(&path, &backup).unwrap();
    let missing = wait_for_instances(&mut person, |reply| reply["settings_error"].is_string());
    assert_eq!(missing["project_delegation"], rules);
    let status = ask_lever(&mut person, json!({"op":"status"}));
    assert_eq!(status["settings_error"], missing["settings_error"]);
    let reason = status["settings_error"].as_str().unwrap().to_lowercase();
    assert!(
        reason.contains("missing") && reason.contains("restore") && reason.contains("restart"),
        "{reason}"
    );
    let public = ask_lever(&mut surface, json!({"op":"instances"}));
    assert!(public["settings_error"].is_string());
    assert!(!public.to_string().contains("private-config"));
    let edit = json!({"op":"set-new-thread","new_thread":{}});
    assert_eq!(ask_lever(&mut person, edit.clone())["code"], "settings-error");
    assert!(!path.exists());
    std::fs::rename(&backup, &path).unwrap();
    let restored = wait_for_instances(&mut person, |reply| reply.get("settings_error").is_none());
    assert_eq!(restored["project_delegation"], rules);
    assert_eq!(ask_lever(&mut person, edit)["reply"], "new-thread");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn missing_or_unsupported_versions_preserve_project_limits_until_the_file_is_repaired() {
    let dir = TempDir::new();
    let path = dir.0.join("lever.json");
    let rules = json!([{"folder":dir.0,"allowed":[]}]);
    let valid = serde_json::to_vec(&json!({"version":SETTINGS_VERSION,"project_delegation":rules})).unwrap();
    write_atomic(&path, &valid);
    let extra = ["--settings".into(), path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);
    let initial = ask_lever(&mut person, json!({"op":"instances"}));
    assert_eq!(initial["project_delegation"], rules, "{initial}");
    let edit = json!({"op":"set-new-thread","new_thread":{"mode":"ask-first"}});
    for document in [json!({}), json!({"version":1}), json!({"version":SETTINGS_VERSION + 1})] {
        let invalid = serde_json::to_vec(&document).unwrap();
        write_atomic(&path, &invalid);
        let failed = wait_for_instances(&mut person, |reply| {
            reply["settings_error"].is_string() || reply["project_delegation"] != rules
        });
        assert_eq!(failed["project_delegation"], rules, "{document}: {failed}");
        assert!(
            failed["settings_error"].as_str().unwrap().contains("version"),
            "{failed}"
        );
        assert_eq!(ask_lever(&mut person, edit.clone())["code"], "settings-error");
        assert_eq!(std::fs::read(&path).unwrap(), invalid);
        write_atomic(&path, &valid);
        let restored = wait_for_instances(&mut person, |reply| reply.get("settings_error").is_none());
        assert_eq!(restored["project_delegation"], rules);
    }
    assert_eq!(ask_lever(&mut person, edit)["reply"], "new-thread");
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["project_delegation"], rules);
    assert_eq!(saved["new_thread"]["mode"], "ask-first");
    assert_eq!(saved["version"], SETTINGS_VERSION);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn no_settings_file_uses_fresh_install_defaults_and_protects_builtins() {
    let dir = TempDir::new();
    let settings_path = dir.0.join("cfg/crowbaros/lever.json");
    assert!(!settings_path.exists());

    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);

    write_frame(&mut person, &json!({ "op": "instances" })).unwrap();
    let insts = read_reply(&mut person);
    assert_eq!(insts["reply"], "instances", "{insts}");
    assert!(insts.get("settings_error").is_none(), "{insts}");

    let oc = find_instance(&insts, "opencode");
    assert_eq!(oc["kind"], "opencode");
    assert_eq!(oc["name"], "OpenCode");
    assert_eq!(oc["enabled"], true);
    assert_eq!(oc["program"], "/usr/local/bin/opencode");
    assert_eq!(oc["args"], json!(["acp"]));
    assert_eq!(oc["builtin"], true);

    let cc = find_instance(&insts, "claude-code");
    assert_eq!(cc["kind"], "claude-code");
    assert_eq!(cc["name"], "Claude Code");
    assert_eq!(cc["enabled"], false);
    assert_eq!(cc["program"], "~/.local/bin/claude");
    assert_eq!(cc["state"], "off");
    assert_eq!(cc["builtin"], true);

    let codex = find_instance(&insts, "builtin-codex");
    assert_eq!(codex["kind"], "codex");
    assert_eq!(codex["name"], "Codex");
    assert_eq!(codex["enabled"], false);
    assert_eq!(codex["program"], "~/.local/bin/codex");
    assert_eq!(codex["state"], "off");
    assert_eq!(codex["builtin"], true);

    let agy = find_instance(&insts, "builtin-antigravity");
    assert_eq!(agy["kind"], "antigravity");
    assert_eq!(agy["name"], "Antigravity");
    assert_eq!(agy["enabled"], false);
    assert_eq!(agy["program"], "agy");
    assert_eq!(agy["args"], json!(["acp"]));
    assert_eq!(agy["state"], "off");
    assert_eq!(agy["builtin"], true);

    write_frame(&mut person, &json!({ "op": "status" })).unwrap();
    let status = read_reply(&mut person);
    assert_eq!(status["reply"], "status");
    assert_eq!(status["harnesses"].as_array().unwrap().len(), 1, "{status}");
    assert_eq!(status["harnesses"][0]["id"], "opencode");
    assert_eq!(status["default_mode"], "full-access");
    assert!(insts["new_thread"]["mode"].is_null());

    for id in ["opencode", "claude-code", "builtin-codex", "builtin-antigravity"] {
        write_frame(&mut person, &json!({ "op": "remove-instance", "id": id })).unwrap();
        let err = read_reply(&mut person);
        assert_eq!(err["reply"], "error", "{err}");
        assert_eq!(err["code"], "refused", "{err}");
    }

    let mut edited = oc.clone();
    edited["enabled"] = json!(false);
    edited["name"] = json!("Renamed OpenCode");
    write_frame(&mut person, &json!({ "op": "update-instance", "instance": edited })).unwrap();
    let updated = read_reply(&mut person);
    assert_eq!(updated["reply"], "instance", "{updated}");
    let oc_after = &updated["instance"];
    assert_eq!(oc_after["enabled"], false);
    assert_eq!(oc_after["name"], "Renamed OpenCode");
    assert_eq!(oc_after["state"], "off");
    let mode = std::fs::metadata(&settings_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "settings file must be private (0600)");
    let saved: Value = serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
    assert_eq!(saved["version"], SETTINGS_VERSION);

    write_frame(&mut person, &json!({ "op": "reset-instance", "id": "opencode" })).unwrap();
    let reset = read_reply(&mut person);
    assert_eq!(reset["reply"], "instance", "{reset}");
    let oc_reset = &reset["instance"];
    assert_eq!(oc_reset["enabled"], true);
    assert_eq!(oc_reset["name"], "OpenCode");
    assert_eq!(oc_reset["program"], "/usr/local/bin/opencode");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn two_instances_run_concurrent_threads_with_own_catalogs_and_persist_across_restart() {
    let dir = TempDir::new();
    let script_a = dir.0.join("script-a.json");
    let script_b = dir.0.join("script-b.json");
    std::fs::write(
        &script_a,
        serde_json::to_vec(&json!({
            "modes": true,
            "models": [{ "id": "work/alpha-1", "name": "Alpha One", "efforts": ["low", "high"] }],
            "default_model": "work/alpha-1",
            "commands": [{ "name": "work-cmd", "description": "Work command" }],
            "turns": [
                {
                    "steps": [
                        { "kind": "ask", "id": "c-1", "title": "Wait for B", "raw_input": { "command": "echo hold" } },
                        { "kind": "text", "text": "answer from work" }
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &script_b,
        serde_json::to_vec(&json!({
            "models": [{ "id": "acp/beta-1", "name": "Beta One", "efforts": ["fast"] }],
            "default_model": "acp/beta-1",
            "commands": [{ "name": "acp-cmd", "description": "ACP command" }],
            "turns": [
                { "steps": [{ "kind": "text", "text": "answer from acp" }] },
                { "steps": [{ "kind": "text", "text": "second answer from acp" }] }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "new_thread": {"mode":"ask-first"},
        "instances": [
            {
                "id": "oc-work",
                "kind": "opencode",
                "name": "Work OpenCode",
                "accent": "#8a7a6a",
                "enabled": true,
                "program": stub_bin(),
                "config_dir": dir.0.join("oc-work-cfg").to_str().unwrap(),
                "args": ["--script", script_a.to_str().unwrap()],
            },
            {
                "id": "custom-acp",
                "kind": "acp",
                "name": "Custom ACP",
                "accent": "#5d87a8",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script_b.to_str().unwrap()],
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());

    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut p1 = handshake(&lever.person);
    let mut p2 = handshake(&lever.person);

    write_frame(&mut p1, &json!({ "op": "models", "instance": "oc-work" })).unwrap();
    let m_work = read_reply(&mut p1);
    assert_eq!(m_work["reply"], "models", "{m_work}");
    assert_eq!(m_work["instance"], "oc-work");
    assert_eq!(m_work["models"][0]["id"], "work/alpha-1");

    write_frame(&mut p1, &json!({ "op": "models", "instance": "custom-acp" })).unwrap();
    let m_acp = read_reply(&mut p1);
    assert_eq!(m_acp["reply"], "models", "{m_acp}");
    assert_eq!(m_acp["instance"], "custom-acp");
    assert_eq!(m_acp["models"][0]["id"], "acp/beta-1");

    write_frame(
        &mut p1,
        &json!({ "op": "efforts", "instance": "oc-work", "model": "work/alpha-1" }),
    )
    .unwrap();
    let e_work = read_reply(&mut p1);
    assert_eq!(e_work["reply"], "efforts");
    assert_eq!(e_work["instance"], "oc-work");
    assert!(
        e_work["efforts"].as_array().unwrap().iter().any(|e| e["id"] == "high"),
        "{e_work}"
    );

    write_frame(
        &mut p1,
        &json!({ "op": "efforts", "instance": "custom-acp", "model": "acp/beta-1" }),
    )
    .unwrap();
    let e_acp = read_reply(&mut p1);
    assert_eq!(e_acp["reply"], "efforts");
    assert_eq!(e_acp["instance"], "custom-acp");
    assert!(
        e_acp["efforts"].as_array().unwrap().iter().any(|e| e["id"] == "fast"),
        "{e_acp}"
    );

    write_frame(
        &mut p1,
        &json!({ "op": "send", "thread": null, "instance": "oc-work", "text": "hold on work" }),
    )
    .unwrap();
    let sent_a = read_reply(&mut p1);
    assert_eq!(sent_a["reply"], "sent", "{sent_a}");
    let tid_a = sent_a["thread"].as_str().unwrap().to_string();
    let req_ev = read_until(&mut p1, |ev| ev["event"] == "request");
    let req_id = req_ev["request"].as_str().unwrap().to_string();

    write_frame(
        &mut p2,
        &json!({ "op": "send", "thread": null, "instance": "custom-acp", "text": "hello acp" }),
    )
    .unwrap();
    let sent_b = read_reply(&mut p2);
    assert_eq!(sent_b["reply"], "sent", "{sent_b}");
    let tid_b = sent_b["thread"].as_str().unwrap().to_string();
    let evs_b = turn_events(&mut p2, &tid_b, 1);
    assert_eq!(text_of(&evs_b), "answer from acp");

    write_frame(
        &mut p1,
        &json!({ "op": "answer", "thread": tid_a, "request": req_id, "answer": "once" }),
    )
    .unwrap();
    let ans_reply = read_reply(&mut p1);
    assert_eq!(ans_reply["reply"], "ok", "{ans_reply}");
    let evs_a = turn_events(&mut p1, &tid_a, 1);
    assert_eq!(text_of(&evs_a), "answer from work");

    write_frame(&mut p1, &json!({ "op": "list" })).unwrap();
    let listed = read_reply(&mut p1);
    let threads = listed["threads"].as_array().unwrap();
    let sum_a = threads.iter().find(|t| t["thread"] == tid_a).unwrap();
    let sum_b = threads.iter().find(|t| t["thread"] == tid_b).unwrap();
    assert_eq!(sum_a["instance"], "oc-work");
    assert_eq!(sum_a["harness_name"], "Work OpenCode");
    assert_eq!(sum_b["instance"], "custom-acp");
    assert_eq!(sum_b["harness_name"], "Custom ACP");

    drop(p1);
    drop(p2);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let mut lever2 = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut p = handshake(&lever2.person);
    let rec_a = resume(&mut p, &tid_a);
    assert_eq!(rec_a["instance"], "oc-work");
    assert_eq!(rec_a["harness_name"], "Work OpenCode");
    let rec_b = resume(&mut p, &tid_b);
    assert_eq!(rec_b["instance"], "custom-acp");
    assert_eq!(rec_b["harness_name"], "Custom ACP");

    let (_, t2) = send(&mut p, Some(&tid_b), "turn two");
    assert_eq!(t2, 2);
    let evs_b2 = turn_events(&mut p, &tid_b, 2);
    assert_eq!(text_of(&evs_b2), "answer from acp");

    lever2.signal(libc::SIGTERM);
    assert_eq!(lever2.wait().code(), Some(0));
}

#[test]
fn live_file_change_applies_to_next_process_without_stopping_turn_and_bad_file_keeps_last_good() {
    let dir = TempDir::new();
    let script_v1 = dir.0.join("script-v1.json");
    let script_v2 = dir.0.join("script-v2.json");
    let script_beta = dir.0.join("script-beta.json");
    std::fs::write(
        &script_beta,
        serde_json::to_vec(&json!({
            "turns": [
                { "steps": [{ "kind": "text", "text": "from-beta" }] }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &script_v1,
        serde_json::to_vec(&json!({
            "modes": true,
            "turns": [
                {
                    "steps": [
                        { "kind": "ask", "id": "c-reload", "title": "Hold while reloading", "raw_input": { "command": "echo wait" } },
                        { "kind": "text", "text": "from-v1" }
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &script_v2,
        serde_json::to_vec(&json!({
            "modes": true,
            "turns": [
                { "steps": [{ "kind": "text", "text": "from-v2" }] }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let settings_path = dir.0.join("lever.json");
    let v1_cfg = json!({
        "version": SETTINGS_VERSION,
        "new_thread": {"mode":"ask-first"},
        "instances": [{
            "id": "alpha",
            "kind": "opencode",
            "name": "Alpha",
            "accent": "#5d87a8",
            "enabled": true,
            "program": stub_bin(),
            "config_dir": dir.0.join("alpha-cfg").to_str().unwrap(),
            "args": ["--script", script_v1.to_str().unwrap()],
        }]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&v1_cfg).unwrap());

    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut p1 = handshake(&lever.person);
    let mut p2 = handshake(&lever.person);

    let (tid, t1) = send(&mut p1, None, "turn one");
    assert_eq!(t1, 1);
    let req_ev = read_until(&mut p1, |ev| ev["event"] == "request");
    let req_id = req_ev["request"].as_str().unwrap().to_string();

    let v2_cfg = json!({
        "version": SETTINGS_VERSION,
        "new_thread": {"mode":"ask-first"},
        "instances": [
            {
                "id": "alpha",
                "kind": "opencode",
                "name": "Alpha v2",
                "accent": "#5d87a8",
                "enabled": true,
                "program": stub_bin(),
                "config_dir": dir.0.join("alpha-cfg").to_str().unwrap(),
                "args": ["--script", script_v2.to_str().unwrap()],
            },
            {
                "id": "beta",
                "kind": "acp",
                "name": "Beta",
                "accent": "#6a8a5d",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script_beta.to_str().unwrap()],
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&v2_cfg).unwrap());

    let reloaded = wait_for_instances(&mut p2, |reply| {
        reply["instances"].as_array().is_some_and(|arr| {
            arr.iter().any(|i| i["id"] == "alpha" && i["name"] == "Alpha v2") && arr.iter().any(|i| i["id"] == "beta")
        })
    });
    assert!(reloaded.get("settings_error").is_none(), "{reloaded}");

    write_frame(
        &mut p1,
        &json!({ "op": "answer", "thread": tid, "request": req_id, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut p1)["reply"], "ok");
    let evs1 = turn_events(&mut p1, &tid, 1);
    assert_eq!(text_of(&evs1), "from-v1");

    let (_, t2) = send(&mut p1, Some(&tid), "turn two");
    assert_eq!(t2, 2);
    let evs2 = turn_events(&mut p1, &tid, 2);
    assert_eq!(text_of(&evs2), "from-v2");

    write_atomic(&settings_path, b"{ not valid json");
    let bad = wait_for_instances(&mut p2, |reply| {
        reply.get("settings_error").and_then(Value::as_str).is_some()
    });
    assert!(
        bad["instances"].as_array().unwrap().iter().any(|i| i["id"] == "alpha"),
        "last good instances must remain after bad file: {bad}"
    );
    write_frame(&mut p2, &json!({ "op": "status" })).unwrap();
    let st = read_reply(&mut p2);
    assert!(st.get("settings_error").and_then(Value::as_str).is_some(), "{st}");

    let (tid_beta, _) = send_on(&mut p2, "beta", "still works");
    let evs_beta = turn_events(&mut p2, &tid_beta, 1);
    assert_eq!(text_of(&evs_beta), "from-beta");

    write_atomic(&settings_path, &serde_json::to_vec_pretty(&v2_cfg).unwrap());
    let fixed = wait_for_instances(&mut p2, |reply| reply.get("settings_error").is_none());
    assert!(fixed.get("settings_error").is_none(), "{fixed}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn send_on(peer: &mut std::os::unix::net::UnixStream, instance: &str, text: &str) -> (String, u64) {
    write_frame(
        peer,
        &json!({ "op": "send", "thread": null, "instance": instance, "text": text }),
    )
    .unwrap();
    let reply = read_reply(peer);
    assert_eq!(reply["reply"], "sent", "{reply}");
    (
        reply["thread"].as_str().unwrap().to_string(),
        reply["turn"].as_u64().unwrap(),
    )
}

#[test]
fn refusals_for_off_removed_not_installed_unsupported_version_and_missing_instances() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [{ "steps": [{ "kind": "text", "text": "ok" }] }] }),
    );
    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "alpha",
                "kind": "acp",
                "name": "Alpha",
                "accent": "#5d87a8",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script.to_str().unwrap()],
            },
            {
                "id": "missing",
                "kind": "acp",
                "name": "Missing",
                "accent": "#5d87a8",
                "enabled": true,
                "program": dir.0.join("does-not-exist").to_str().unwrap(),
            },
            {
                "id": "old-oc",
                "kind": "opencode",
                "name": "Old OpenCode",
                "accent": "#8a7a6a",
                "enabled": true,
                "program": stub_bin(),
                "config_dir": dir.0.join("old-oc-cfg").to_str().unwrap(),
                "args": ["--script", script.to_str().unwrap()],
                "env": { "STUB_VERSION": "1.5.0" },
            },
            {
                "id": "claude-code",
                "kind": "claude-code",
                "name": "Claude Code",
                "accent": "#c97b4b",
                "enabled": true,
                "program": stub_bin(),
                "env": { "STUB_VERSION": "2.1.0" },
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());

    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);

    let probed = wait_for_instances(&mut person, |reply| {
        find_instance(reply, "old-oc")["state"] == "unsupported-version"
            && find_instance(reply, "claude-code")["state"] == "unsupported-version"
            && find_instance(reply, "missing")["state"] == "not-installed"
            && find_instance(reply, "alpha")["state"] == "ready"
    });
    assert_eq!(find_instance(&probed, "old-oc")["version"], "1.5.0");
    assert_eq!(find_instance(&probed, "claude-code")["version"], "2.1.0");

    write_frame(
        &mut person,
        &json!({ "op": "send", "thread": null, "instance": "missing", "text": "hi" }),
    )
    .unwrap();
    let err = read_reply(&mut person);
    assert_eq!(err["reply"], "error");
    assert_eq!(err["code"], "not-installed", "{err}");

    write_frame(
        &mut person,
        &json!({ "op": "send", "thread": null, "instance": "old-oc", "text": "hi" }),
    )
    .unwrap();
    let err = read_reply(&mut person);
    assert_eq!(err["reply"], "error");
    assert_eq!(err["code"], "unsupported-version", "{err}");

    write_frame(
        &mut person,
        &json!({ "op": "send", "thread": null, "instance": "ghost", "text": "hi" }),
    )
    .unwrap();
    let err = read_reply(&mut person);
    assert_eq!(err["reply"], "error");
    assert_eq!(err["code"], "no-instance", "{err}");

    write_frame(
        &mut person,
        &json!({ "op": "send", "thread": null, "instance": "claude-code", "text": "hi" }),
    )
    .unwrap();
    let err = read_reply(&mut person);
    assert_eq!(err["reply"], "error");
    assert_eq!(err["code"], "unsupported-version", "{err}");

    let (tid, _) = send_on(&mut person, "alpha", "hello alpha");
    let evs = turn_events(&mut person, &tid, 1);
    assert_eq!(text_of(&evs), "ok");

    let mut alpha_off = find_instance(&probed, "alpha").clone();
    alpha_off["enabled"] = json!(false);
    write_frame(&mut person, &json!({ "op": "update-instance", "instance": alpha_off })).unwrap();
    assert_eq!(read_reply(&mut person)["reply"], "instance");

    write_frame(&mut person, &json!({ "op": "send", "thread": tid, "text": "more" })).unwrap();
    let err = read_reply(&mut person);
    assert_eq!(err["reply"], "error");
    assert_eq!(err["code"], "instance-off", "{err}");
    let rec = resume(&mut person, &tid);
    assert_eq!(rec["turns"][0]["answer"], "ok");

    write_frame(&mut person, &json!({ "op": "remove-instance", "id": "alpha" })).unwrap();
    assert_eq!(read_reply(&mut person)["reply"], "ok");

    write_frame(&mut person, &json!({ "op": "send", "thread": tid, "text": "more" })).unwrap();
    let err = read_reply(&mut person);
    assert_eq!(err["reply"], "error");
    assert_eq!(err["code"], "instance-removed", "{err}");
    let rec2 = resume(&mut person, &tid);
    assert_eq!(rec2["turns"][0]["answer"], "ok");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn new_thread_uses_configured_start_or_persisted_last_pick_across_restart() {
    let dir = TempDir::new();
    let s1 = dir.0.join("s1.json");
    let s2 = dir.0.join("s2.json");
    std::fs::write(
        &s1,
        serde_json::to_vec(&json!({
            "models": [{ "id": "one/m1", "name": "One" }],
            "default_model": "one/m1",
            "modes": true,
            "turns": [{ "steps": [{ "kind": "text", "text": "from-one" }] }]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &s2,
        serde_json::to_vec(&json!({
            "models": [{ "id": "two/m2", "name": "Two", "efforts": ["high"] }],
            "default_model": "two/m2",
            "turns": [{ "steps": [{ "kind": "text", "text": "from-two" }] }]
        }))
        .unwrap(),
    )
    .unwrap();

    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "one",
                "kind": "opencode",
                "name": "One",
                "accent": "#8a7a6a",
                "enabled": true,
                "program": stub_bin(),
                "config_dir": dir.0.join("one-cfg").to_str().unwrap(),
                "args": ["--script", s1.to_str().unwrap()],
            },
            {
                "id": "two",
                "kind": "acp",
                "name": "Two",
                "accent": "#5d87a8",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", s2.to_str().unwrap()],
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];

    {
        let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
        let mut person = handshake(&lever.person);
        write_frame(
            &mut person,
            &json!({
                "op": "set-last-pick",
                "last_pick": { "instance": "two", "model": "two/m2", "effort": "high" }
            }),
        )
        .unwrap();
        let reply = read_reply(&mut person);
        assert_eq!(reply["reply"], "last-pick", "{reply}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }

    {
        let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
        let mut person = handshake(&lever.person);
        write_frame(&mut person, &json!({ "op": "status" })).unwrap();
        let st = read_reply(&mut person);
        assert_eq!(st["last_pick"]["instance"], "two");
        assert_eq!(st["last_pick"]["model"], "two/m2");
        assert_eq!(st["last_pick"]["effort"], "high");

        let (tid, _) = send(&mut person, None, "use last pick");
        let evs = turn_events(&mut person, &tid, 1);
        assert_eq!(text_of(&evs), "from-two");
        let rec = resume(&mut person, &tid);
        assert_eq!(rec["instance"], "two");

        write_frame(
            &mut person,
            &json!({
                "op": "set-new-thread",
                "new_thread": { "instance": "one", "model": "one/m1", "mode": "full-access" }
            }),
        )
        .unwrap();
        assert_eq!(read_reply(&mut person)["reply"], "new-thread");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }

    {
        let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
        let mut person = handshake(&lever.person);
        let (tid, _) = send(&mut person, None, "use configured start");
        let evs = turn_events(&mut person, &tid, 1);
        assert_eq!(text_of(&evs), "from-one");
        let rec = resume(&mut person, &tid);
        assert_eq!(rec["instance"], "one");
        assert_eq!(rec["mode"], "full-access");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn second_opencode_instance_isolates_config_and_xdg_directories() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [{ "steps": [{ "kind": "text", "text": "isolated" }] }] }),
    );
    let dump_a = dir.0.join("env-a.txt");
    let dump_b = dir.0.join("env-b.txt");
    let wrapper = dir.0.join("oc-wrapper.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'opencode v2.4.1'; exit 0; fi\nprintf 'CFG=%s\\nDATA=%s\\nSTATE=%s\\nCACHE=%s\\n' \"$OPENCODE_CONFIG_DIR\" \"$XDG_DATA_HOME\" \"$XDG_STATE_HOME\" \"$XDG_CACHE_HOME\" > \"$ENV_DUMP_FILE\"\nexec \"{}\" \"$@\"\n",
            stub_bin()
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&wrapper, perms).unwrap();

    let cfg_a = dir.0.join("oc-personal");
    let cfg_b = dir.0.join("oc-work");
    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "oc-personal",
                "kind": "opencode",
                "name": "Personal OpenCode",
                "accent": "#8a7a6a",
                "enabled": true,
                "program": wrapper.to_str().unwrap(),
                "config_dir": cfg_a.to_str().unwrap(),
                "args": ["--script", script.to_str().unwrap()],
                "env": { "ENV_DUMP_FILE": dump_a.to_str().unwrap() },
            },
            {
                "id": "oc-work",
                "kind": "opencode",
                "name": "Work OpenCode",
                "accent": "#5d87a8",
                "enabled": true,
                "program": wrapper.to_str().unwrap(),
                "config_dir": cfg_b.to_str().unwrap(),
                "args": ["--script", script.to_str().unwrap()],
                "env": { "ENV_DUMP_FILE": dump_b.to_str().unwrap() },
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];

    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);

    let (t_a, _) = send_on(&mut person, "oc-personal", "hello personal");
    assert_eq!(text_of(&turn_events(&mut person, &t_a, 1)), "isolated");
    let (t_b, _) = send_on(&mut person, "oc-work", "hello work");
    assert_eq!(text_of(&turn_events(&mut person, &t_b, 1)), "isolated");

    let env_a = std::fs::read_to_string(&dump_a).unwrap();
    let env_b = std::fs::read_to_string(&dump_b).unwrap();
    assert!(env_a.contains(&format!("CFG={}", cfg_a.display())), "{env_a}");
    assert!(env_a.contains(&format!("DATA={}/data", cfg_a.display())), "{env_a}");
    assert!(env_a.contains(&format!("STATE={}/state", cfg_a.display())), "{env_a}");
    assert!(env_a.contains(&format!("CACHE={}/cache", cfg_a.display())), "{env_a}");
    assert!(env_b.contains(&format!("CFG={}", cfg_b.display())), "{env_b}");
    assert!(env_b.contains(&format!("DATA={}/data", cfg_b.display())), "{env_b}");
    assert!(env_b.contains(&format!("STATE={}/state", cfg_b.display())), "{env_b}");
    assert!(env_b.contains(&format!("CACHE={}/cache", cfg_b.display())), "{env_b}");
    assert_ne!(env_a, env_b);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn capability_watch_reaches_only_the_person_socket() {
    let dir = TempDir::new();
    let path = dir.0.join("lever.json");
    write_atomic(
        &path,
        &serde_json::to_vec(&json!({"version":SETTINGS_VERSION})).unwrap(),
    );
    let extra = vec!["--settings".into(), path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let mut editor = handshake(&lever.person);
    for peer in [&mut person, &mut surface] {
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write_frame(peer, &json!({"op":"watch"})).unwrap();
        assert_eq!(read_reply(peer)["reply"], "activity");
    }
    write_frame(
        &mut editor,
        &json!({"op":"add-provider","provider":{
            "id":"art","kind":"openai-images","name":"Private Art","base_url":"http://localhost:8833"
        }}),
    )
    .unwrap();
    let reply = read_reply(&mut editor);
    assert_eq!(reply["reply"], "capability-status", "{reply}");
    let event = read_until(&mut person, |frame| {
        frame["event"] == "capability-status" && frame["image_generation"]["providers"][0]["name"] == "Private Art"
    });
    assert_eq!(event["image_generation"], reply["image_generation"]);
    let folder = dir.0.join("Private project");
    std::fs::create_dir(&folder).unwrap();
    let projects = json!([{"folder":folder,"image_generation":{"mode":"provider","provider":"art"}}]);
    write_frame(
        &mut editor,
        &json!({"op":"set-project-capabilities","expected":[],"projects":projects}),
    )
    .unwrap();
    assert_eq!(read_reply(&mut editor)["project_capabilities"], projects);
    let event = read_until(&mut person, |frame| {
        frame["event"] == "capability-status" && frame["project_capabilities"].is_array()
    });
    assert_eq!(event["project_capabilities"], projects);
    write_frame(&mut surface, &json!({"op":"instances"})).unwrap();
    read_until(&mut surface, |frame| {
        assert_ne!(frame["event"], "capability-status");
        assert!(!frame.to_string().contains("Private Art"));
        assert!(!frame.to_string().contains("Private project"));
        frame["reply"] == "instances"
    });
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn surface_socket_sanitizes_instances_reply_and_broadcast() {
    let dir = TempDir::new();
    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "delegation": {"disabled":["private-id"]},
        "instances": [
            {
                "id": "custom-acp",
                "kind": "acp",
                "name": "Secret ACP",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_bin(),
                "config_dir": "/tmp/private-config",
                "args": ["--secret-flag"],
                "env": { "API_TOKEN": "top-secret-token" },
                "sensitive_env": ["SENSITIVE_KEY"],
                "watch_paths": ["/tmp/private-watch"]
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);

    let mut person = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);

    write_frame(&mut person, &json!({ "op": "instances" })).unwrap();
    let p_reply = read_reply(&mut person);
    assert!(p_reply["settings_path"].is_string(), "{p_reply}");
    assert_eq!(p_reply["delegation"]["disabled"], json!(["private-id"]));
    let p_inst = find_instance(&p_reply, "custom-acp");
    assert_eq!(p_inst["env"]["API_TOKEN"], "top-secret-token");
    assert_eq!(p_inst["config_dir"], "/tmp/private-config");

    write_frame(&mut surface, &json!({ "op": "instances" })).unwrap();
    let s_reply = read_reply(&mut surface);
    assert!(s_reply.get("settings_path").is_none(), "{s_reply}");
    let s_inst = find_instance(&s_reply, "custom-acp");
    assert_eq!(s_inst["name"], "Secret ACP");
    assert_eq!(s_inst["program"], "");
    assert!(s_inst.get("config_dir").is_none(), "{s_inst}");
    assert!(
        s_inst.get("args").is_none_or(|v| v.as_array().unwrap().is_empty()),
        "{s_inst}"
    );
    assert!(
        s_inst.get("env").is_none_or(|v| v.as_object().unwrap().is_empty()),
        "{s_inst}"
    );
    assert!(
        s_inst
            .get("watch_paths")
            .is_none_or(|v| v.as_array().unwrap().is_empty()),
        "{s_inst}"
    );
    assert!(s_inst.get("signed_in_as").is_none(), "{s_inst}");

    write_frame(&mut surface, &json!({ "op": "watch" })).unwrap();
    assert_eq!(read_reply(&mut surface)["reply"], "activity");

    let mut edited = p_inst.clone();
    edited["name"] = json!("Updated Secret ACP");
    write_frame(&mut person, &json!({ "op": "update-instance", "instance": edited })).unwrap();
    assert_eq!(read_reply(&mut person)["reply"], "instance");

    surface.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let ev = loop {
        let f = read_frame(&mut surface).unwrap();
        if f["event"] == "instances" {
            break f;
        }
    };
    assert!(ev.get("settings_path").is_none(), "{ev}");
    assert!(ev.get("delegation").is_none());
    let ev_inst = find_instance(&ev, "custom-acp");
    assert_eq!(ev_inst["name"], "Updated Secret ACP");
    assert_eq!(ev_inst["program"], "");
    assert!(
        ev_inst.get("env").is_none_or(|v| v.as_object().unwrap().is_empty()),
        "{ev_inst}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn clearing_full_access_in_new_thread_starts_next_thread_in_ask_first() {
    let dir = TempDir::new();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_vec(&json!({
            "modes": true,
            "turns": [{ "steps": [{ "kind": "text", "text": "ok" }] }]
        }))
        .unwrap(),
    )
    .unwrap();
    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "acp-1",
                "kind": "acp",
                "name": "ACP 1",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script.to_str().unwrap()]
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);

    write_frame(&mut person, &json!({ "op": "set-default-mode", "mode": "full-access" })).unwrap();
    assert_eq!(read_reply(&mut person)["reply"], "default-mode");

    write_frame(&mut person, &json!({ "op": "set-new-thread", "new_thread": {} })).unwrap();
    assert_eq!(read_reply(&mut person)["reply"], "new-thread");

    write_frame(&mut person, &json!({ "op": "status" })).unwrap();
    let st = read_reply(&mut person);
    assert_eq!(st["default_mode"], "ask-first", "{st}");

    let (tid, _) = send_on(&mut person, "acp-1", "check mode");
    let _ = turn_events(&mut person, &tid, 1);
    write_frame(&mut person, &json!({ "op": "resume", "thread": tid })).unwrap();
    let resumed = read_reply(&mut person);
    assert_eq!(resumed["mode"], "ask-first", "{resumed}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn mid_reload_new_thread_starts_with_new_settings_while_active_thread_finishes() {
    let dir = TempDir::new();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_vec(&json!({
            "modes": true,
            "turns": [
                {
                    "steps": [
                        { "kind": "ask", "id": "c-1", "title": "Hold", "raw_input": { "command": "echo hold" } },
                        { "kind": "text", "text": "done" }
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let seen_file = dir.0.join("seen-tags.txt");
    let wrapper = dir.0.join("tag-wrapper.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'opencode v2.4.1'; exit 0; fi\necho \"$ENV_TAG\" >> \"{}\"\nexec \"{}\" \"$@\"\n",
            seen_file.display(),
            stub_bin()
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&wrapper, perms).unwrap();

    let settings_path = dir.0.join("lever.json");
    let make_cfg = |tag: &str| {
        json!({
            "version": SETTINGS_VERSION,
            "new_thread": {"mode":"ask-first"},
            "instances": [
                {
                    "id": "oc-1",
                    "kind": "opencode",
                    "name": "OC 1",
                    "accent": "#49D7E8",
                    "enabled": true,
                    "program": wrapper.to_str().unwrap(),
                    "config_dir": dir.0.join("oc-1-cfg").to_str().unwrap(),
                    "args": ["--script", script.to_str().unwrap()],
                    "env": { "ENV_TAG": tag }
                }
            ]
        })
    };
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&make_cfg("v1")).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person_a = handshake(&lever.person);
    let mut person_b = handshake(&lever.person);

    let (t1, _) = send_on(&mut person_a, "oc-1", "first");
    let req1 = wait_for_request(&mut person_a, &t1);

    write_atomic(&settings_path, &serde_json::to_vec_pretty(&make_cfg("v2")).unwrap());
    wait_for_instances(&mut person_b, |r| find_instance(r, "oc-1")["env"]["ENV_TAG"] == "v2");

    let (t2, _) = send_on(&mut person_b, "oc-1", "second");
    let req2 = wait_for_request(&mut person_b, &t2);
    write_frame(
        &mut person_b,
        &json!({ "op": "answer", "thread": t2, "request": req2, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut person_b)["reply"], "ok");
    assert_eq!(text_of(&turn_events(&mut person_b, &t2, 1)), "done");

    write_frame(
        &mut person_a,
        &json!({ "op": "answer", "thread": t1, "request": req1, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut person_a)["reply"], "ok");
    assert_eq!(text_of(&turn_events(&mut person_a, &t1, 1)), "done");

    let tags: Vec<String> = std::fs::read_to_string(&seen_file)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(tags, vec!["v1".to_string(), "v2".to_string()]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn disabling_new_thread_instance_falls_through_and_independent_instances_share_session_ids() {
    let dir = TempDir::new();
    let script_a = dir.0.join("script-a.json");
    let script_b = dir.0.join("script-b.json");
    std::fs::write(
        &script_a,
        serde_json::to_vec(&json!({
            "modes": true,
            "session_id": "shared-ses-1",
            "turns": [
                { "steps": [{ "kind": "ask", "id": "a-1", "title": "Hold A", "raw_input": { "command": "echo a" } }, { "kind": "text", "text": "from-a" }] }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &script_b,
        serde_json::to_vec(&json!({
            "session_id": "shared-ses-1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "from-b-1" }] },
                { "steps": [{ "kind": "text", "text": "from-b-2" }] }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "inst-a",
                "kind": "opencode",
                "name": "Inst A",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_bin(),
                "config_dir": dir.0.join("inst-a-cfg").to_str().unwrap(),
                "args": ["--script", script_a.to_str().unwrap()]
            },
            {
                "id": "inst-b",
                "kind": "acp",
                "name": "Inst B",
                "accent": "#6D8191",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script_b.to_str().unwrap()]
            }
        ],
        "new_thread": { "instance": "inst-a", "mode": "ask-first" }
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person_a = handshake(&lever.person);
    let mut person_b = handshake(&lever.person);

    let (ta, _) = send_on(&mut person_a, "inst-a", "hi a");
    let req_a = wait_for_request(&mut person_a, &ta);

    let (tb, _) = send_on(&mut person_b, "inst-b", "hi b");
    assert_eq!(text_of(&turn_events(&mut person_b, &tb, 1)), "from-b-1");

    write_frame(
        &mut person_a,
        &json!({ "op": "answer", "thread": ta, "request": req_a, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_reply(&mut person_a)["reply"], "ok");
    assert_eq!(text_of(&turn_events(&mut person_a, &ta, 1)), "from-a");

    write_frame(&mut person_b, &json!({ "op": "delete", "thread": tb })).unwrap();
    assert_eq!(read_reply(&mut person_b)["reply"], "deleted");

    write_frame(&mut person_b, &json!({ "op": "instances" })).unwrap();
    let insts = read_until(&mut person_b, |f| f["reply"] == "instances");
    let mut inst_a = find_instance(&insts, "inst-a").clone();
    inst_a["enabled"] = json!(false);
    write_frame(&mut person_b, &json!({ "op": "update-instance", "instance": inst_a })).unwrap();
    assert_eq!(
        read_until(&mut person_b, |f| f["reply"] == "instance")["reply"],
        "instance"
    );

    write_frame(&mut person_b, &json!({ "op": "send", "text": "default pick" })).unwrap();
    let sent = read_until(&mut person_b, |f| f["reply"] == "sent");
    let tc = sent["thread"].as_str().unwrap().to_string();
    assert_eq!(text_of(&turn_events(&mut person_b, &tc, 1)), "from-b-1");

    write_frame(&mut person_a, &json!({ "op": "resume", "thread": ta })).unwrap();
    let resumed_a = read_until(&mut person_a, |f| f["reply"] == "resumed");
    assert_eq!(resumed_a["instance"], "inst-a");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn removing_instance_unblocks_pending_models_and_bad_settings_blocks_writes() {
    let dir = TempDir::new();
    let script = dir.0.join("slow-models.json");
    let log = dir.0.join("slow.log");
    std::fs::write(
        &script,
        serde_json::to_vec(&json!({
            "new_session_waits_for": dir.0.join("never"),
            "models": [{ "id": "slow/m1", "name": "Slow M1" }],
            "default_model": "slow/m1"
        }))
        .unwrap(),
    )
    .unwrap();
    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "slow-acp",
                "kind": "acp",
                "name": "Slow ACP",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script.to_str().unwrap(), "--log", log.to_str().unwrap()]
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut waiter = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    write_frame(&mut waiter, &json!({ "op": "models", "instance": "slow-acp" })).unwrap();
    wait_until("the harness to be asked for its Models", || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("session/new")
    });
    write_frame(&mut admin, &json!({ "op": "remove-instance", "id": "slow-acp" })).unwrap();
    assert_eq!(read_reply(&mut admin)["reply"], "ok");

    let err = read_reply(&mut waiter);
    assert_eq!(err["reply"], "error", "{err}");
    assert_eq!(err["code"], "instance-removed", "{err}");

    write_atomic(&settings_path, b"{ broken");
    wait_for_instances(&mut admin, |r| {
        r.get("settings_error").and_then(Value::as_str).is_some()
    });
    write_frame(&mut admin, &json!({ "op": "set-new-thread", "new_thread": {} })).unwrap();
    let refused = read_reply(&mut admin);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(refused["code"], "settings-error", "{refused}");
    assert_eq!(std::fs::read(&settings_path).unwrap(), b"{ broken");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn project_delegation_is_private_and_a_recreated_harness_needs_permission_again() {
    let dir = TempDir::new();
    let folder = dir.0.join("private-project");
    std::fs::create_dir(&folder).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"models":[{"id":"one","name":"One"}],"turns":[{"steps":[{"kind":"text","text":"ok"}]}]}),
    );
    let alpha = json!({"id":"alpha","kind":"acp","name":"Alpha","program":stub_bin(),"args":["--script",script]});
    let path = dir.0.join("lever.json");
    write_atomic(
        &path,
        &serde_json::to_vec(&json!({"version":SETTINGS_VERSION,"instances":[alpha]})).unwrap(),
    );
    let extra = vec!["--settings".into(), path.to_str().unwrap().into()];
    let start = || RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut lever = start();
    let mut person = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let sent = ask_lever(
        &mut person,
        json!({"op":"send","cwd":folder,"instance":"alpha","text":"work"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    turn_events(&mut person, thread, sent["turn"].as_u64().unwrap());
    assert_eq!(ask_lever(&mut surface, json!({"op":"watch"}))["reply"], "activity");
    let rules = json!([{"folder":folder,"allowed":["alpha"]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    assert_eq!(ask_lever(&mut surface, set.clone())["code"], "unsupported");
    assert_eq!(ask_lever(&mut person, set.clone())["reply"], "ok");
    let updated = read_until(&mut surface, |frame| frame["event"] == "instances");
    assert!(updated.get("project_delegation").is_none());
    assert!(!updated.to_string().contains("private-project"));
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(read()["version"], SETTINGS_VERSION);
    assert_eq!(read()["project_delegation"], rules);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let mut lever = start();
    let mut person = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let query = json!({"op":"delegate-targets","thread":thread,"instance":"alpha"});
    assert_eq!(
        ask_lever(&mut person, json!({"op":"instances"}))["project_delegation"],
        rules
    );
    assert_eq!(ask_lever(&mut person, set)["code"], "refused");
    assert_eq!(
        ask_lever(&mut person, json!({"op":"remove-instance","id":"alpha"}))["reply"],
        "ok"
    );
    let empty = json!([{"folder":folder,"allowed":[]}]);
    assert_eq!(read()["project_delegation"], empty);
    assert_eq!(
        ask_lever(&mut person, json!({"op":"add-instance","instance":alpha}))["reply"],
        "instance"
    );
    let snapshot = ask_lever(&mut surface, json!({"op":"instances"}));
    assert!(snapshot.get("project_delegation").is_none());
    let restricted = ask_lever(&mut surface, query.clone());
    assert_eq!(restricted["targets"][0]["status"], "project-restricted");
    assert!(!restricted.to_string().contains("private-project"));
    let mut updated = read();
    updated["project_delegation"] = rules.clone();
    write_atomic(&path, &serde_json::to_vec(&updated).unwrap());
    wait_for_instances(&mut person, |r| r["project_delegation"] == rules);
    assert_ne!(
        ask_lever(&mut surface, query)["targets"][0]["status"],
        "project-restricted"
    );
    let remove = json!({"op":"set-project-delegation","expected":rules,"projects":[]});
    assert_eq!(ask_lever(&mut person, remove)["reply"], "ok");
    assert_eq!(read()["version"], SETTINGS_VERSION);
    assert!(read().get("project_delegation").is_none());
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn malformed_delegation_details_stay_off_the_surface_socket() {
    let dir = TempDir::new();
    let path = dir.0.join("lever.json");
    let cfg = json!({"version":SETTINGS_VERSION,"instances":[],"delegation":{"when":"private-choice"}});
    write_atomic(&path, &serde_json::to_vec(&cfg).unwrap());
    let extra = vec!["--settings".into(), path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let change = json!({"op":"set-free-models","enabled":true});
    let explained = ask_lever(&mut person, change.clone());
    assert_eq!(explained["code"], "settings-error");
    assert!(explained["message"].as_str().unwrap().contains("private-choice"));
    let generic = ask_lever(&mut surface, json!({"op":"instances"}))["settings_error"].clone();
    assert!(generic.is_string());
    for request in [change, json!({"op":"set-free-models"})] {
        let refusal = ask_lever(&mut surface, request);
        assert_eq!(refusal["code"], "settings-error");
        assert!(!refusal.to_string().contains("private-choice"));
        assert!(!refusal.to_string().contains("lever.json"));
        assert_eq!(refusal["message"], generic);
    }
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn only_the_person_can_change_delegation_and_the_choice_outlasts_a_restart() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "models":[{"id":"one","name":"One"}],
            "turns":[{"steps":[{"kind":"text","text":"done"}]}]
        }),
    );
    let path = dir.0.join("lever.json");
    let mut cfg = json!({"version":SETTINGS_VERSION,"instances":[
        {"id":"alpha","kind":"acp","name":"Alpha","program":stub_bin(),"args":["--script",script]}
    ]});
    write_atomic(&path, &serde_json::to_vec(&cfg).unwrap());
    let extra = vec!["--settings".into(), path.to_str().unwrap().into()];
    let start = || RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut lever = start();
    let mut p = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let (tid, turn) = send_on(&mut p, "alpha", "hello");
    turn_events(&mut p, &tid, turn);
    let query = json!({"op":"delegate-targets","thread":tid,"instance":"alpha"});
    let first = ask_lever(&mut p, query.clone());
    assert_eq!(first["delegation"], "whenever-useful", "{first}");
    assert_eq!(first["targets"][0]["status"], "no-models");
    let ask = json!({"when":"ask-before-delegating","disabled":["alpha"]});
    let save = json!({"op":"set-delegation","expected":{},"delegation":ask});
    assert_eq!(ask_lever(&mut surface, save.clone())["code"], "unsupported");
    assert_eq!(ask_lever(&mut p, save.clone())["reply"], "ok");
    let snapshot = ask_lever(&mut p, json!({"op":"instances"}));
    assert_eq!(snapshot["delegation"], ask);
    assert!(
        ask_lever(&mut surface, json!({"op":"instances"}))
            .get("delegation")
            .is_none()
    );
    let unknown = json!({"op":"set-delegation","expected":ask,"delegation":{"disabled":["missing"]}});
    assert_eq!(ask_lever(&mut p, unknown)["code"], "no-instance");
    assert_eq!(find_instance(&snapshot, "alpha")["enabled"], true);
    let restricted = ask_lever(&mut surface, query.clone());
    assert_eq!(restricted["delegation"], "ask-before-delegating");
    assert_eq!(restricted["targets"][0]["status"], "delegation-off");
    assert_eq!(restricted["targets"][0]["models"], json!([]));
    assert_eq!(ask_lever(&mut p, save.clone())["code"], "refused");
    for bad in [
        json!([]),
        json!(["whenever-useful"]),
        json!({"when":"always"}),
        json!({"unknown":true}),
        json!({"disabled":["bad id"]}),
        json!({"levels":0}),
        json!({"levels":6}),
        json!({"active":0}),
        json!({"active":17}),
    ] {
        let reply = ask_lever(&mut p, json!({"op":"set-delegation","expected":ask,"delegation":bad}));
        assert_eq!(reply["code"], "invalid-request", "{reply}");
    }
    let change = |expected: &Value, next: &Value| json!({"op":"set-delegation","expected":expected,"delegation":next});
    let deeper = json!({"when":"ask-before-delegating","disabled":["alpha"],"levels":5,"active":1});
    assert_eq!(ask_lever(&mut p, change(&ask, &deeper))["reply"], "ok");
    assert_eq!(ask_lever(&mut p, json!({"op":"instances"}))["delegation"], deeper);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let mut lever = start();
    let mut p = handshake(&lever.person);
    assert_eq!(ask_lever(&mut p, json!({"op":"instances"}))["delegation"], deeper);
    let defaults = json!({"when":"ask-before-delegating","disabled":["alpha"],"levels":3,"active":8});
    assert_eq!(ask_lever(&mut p, change(&deeper, &defaults))["reply"], "ok");
    assert_eq!(ask_lever(&mut p, json!({"op":"instances"}))["delegation"], ask);
    let removed = ask_lever(&mut p, json!({"op":"remove-instance","id":"alpha"}));
    assert_eq!(removed["reply"], "ok", "{removed}");
    let clear = json!({"op":"set-delegation","expected":ask,"delegation":{}});
    assert_eq!(ask_lever(&mut p, clear)["code"], "no-instance");
    let keep = json!({"op":"set-delegation","expected":ask,"delegation":{"disabled":["alpha"]}});
    assert_eq!(ask_lever(&mut p, keep)["reply"], "ok");
    let restored = ask_lever(&mut p, json!({"op":"add-instance","instance":cfg["instances"][0]}));
    assert_eq!(restored["reply"], "instance", "{restored}");
    assert_eq!(
        ask_lever(&mut p, query.clone())["targets"][0]["status"],
        "delegation-off"
    );
    let only = json!({"when":"only-when-i-ask"});
    cfg["delegation"] = only.clone();
    write_atomic(&path, &serde_json::to_vec(&cfg).unwrap());
    wait_for_instances(&mut p, |r| r["delegation"] == only);
    let latest = ask_lever(&mut p, query.clone());
    assert_eq!(latest["delegation"], "only-when-i-ask");
    assert_ne!(latest["targets"][0]["status"], "delegation-off");
    cfg["delegation"] = json!([]);
    write_atomic(&path, &serde_json::to_vec(&cfg).unwrap());
    let broken = wait_for_instances(&mut p, |r| r["settings_error"].is_string());
    assert_eq!(broken["delegation"], only);
    let blocked = ask_lever(&mut p, query);
    assert!(blocked.get("delegation").is_none());
    assert_eq!(blocked["targets"][0]["status"], "settings-error");
    assert_eq!(ask_lever(&mut p, save)["code"], "settings-error");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn targets_explain_unavailable_instances_without_disclosing_settings() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "models":[{"id":"one","name":"One"},{"id":"hidden","name":"Hidden"}],
            "turns":[{"steps":[{"kind":"text","text":"done"}]}]
        }),
    );
    let settings = dir.0.join("lever.json");
    let cfg = json!({"version":SETTINGS_VERSION,"instances":[
        {"id":"alpha","kind":"acp","name":"Alpha","program":stub_bin(),"args":["--script",script],
         "env":{"EXAMPLE_OPTION":"private-setting"},"models":{"hidden":["hidden"],"added":[{"id":"unlisted"}]}},
        {"id":"off","kind":"acp","name":"Off","program":stub_bin(),"enabled":false},
        {"id":"locked","kind":"acp","name":"Locked","program":stub_bin(),"sensitive_env":["EXAMPLE_SECRET"]},
        {"id":"missing","kind":"acp","name":"Missing","program":dir.0.join("missing")},
        {"id":"free","kind":"opencode","name":"Free","program":stub_bin(),"config_dir":dir.0.join("free"),"free_hosted_models":true,
         "env":{"STUB_VERSION":"2.4.5"}},
        {"id":"signed-out","kind":"opencode","name":"Signed out","program":stub_bin(),"config_dir":dir.0.join("empty"),
         "env":{"STUB_VERSION":"2.4.5"}}
    ]});
    write_atomic(&settings, &serde_json::to_vec(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut p = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let (tid, turn) = send_on(&mut p, "alpha", "hello");
    turn_events(&mut p, &tid, turn);
    let instances = ask_lever(&mut p, json!({"op":"instances"}));
    assert_eq!(find_instance(&instances, "signed-out")["state"], "not-signed-in");
    assert_eq!(find_instance(&instances, "free")["state"], "not-signed-in");
    let query = json!({"op":"delegate-targets","thread":tid});
    let reply = ask_lever(&mut p, query.clone());
    assert_eq!(reply["reply"], "delegate-targets", "{reply}");
    assert_eq!(ask_lever(&mut surface, query), reply);
    let targets = reply["targets"].as_array().unwrap();
    for (id, status) in [
        ("off", "off"),
        ("locked", "locked"),
        ("signed-out", "unsupported-settings"),
        ("free", "catalog-unknown"),
        ("missing", "not-installed"),
        ("alpha", "no-models"),
    ] {
        let target = targets.iter().find(|t| t["instance"] == id).unwrap();
        assert_eq!(target["status"], status, "{target}");
        assert_eq!(target["models"], json!([]), "{target}");
    }
    for private in [
        "EXAMPLE_OPTION",
        "EXAMPLE_SECRET",
        "private-setting",
        "program",
        "config_dir",
        "args",
        "signed_in_as",
        "state_detail",
    ] {
        assert!(!reply.to_string().contains(private));
    }
    assert_eq!(
        ask_lever(&mut p, json!({"op":"remove-instance","id":"off"}))["reply"],
        "ok"
    );
    let absent = ask_lever(&mut p, json!({"op":"delegate-targets","thread":tid,"instance":"off"}));
    assert_eq!(absent["code"], "no-instance");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn sensitive_env_instance_reports_locked_and_refuses_send_and_models() {
    let dir = TempDir::new();
    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "secret-acp",
                "kind": "acp",
                "name": "Secret ACP",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_bin(),
                "sensitive_env": ["API_KEY"]
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);

    write_frame(&mut person, &json!({ "op": "instances" })).unwrap();
    let insts = read_reply(&mut person);
    assert_eq!(find_instance(&insts, "secret-acp")["state"], "locked", "{insts}");

    write_frame(
        &mut person,
        &json!({ "op": "send", "thread": null, "instance": "secret-acp", "text": "hello" }),
    )
    .unwrap();
    let err = read_reply(&mut person);
    assert_eq!(err["reply"], "error", "{err}");
    assert_eq!(err["code"], "locked", "{err}");

    write_frame(&mut person, &json!({ "op": "models", "instance": "secret-acp" })).unwrap();
    let merr = read_reply(&mut person);
    assert_eq!(merr["reply"], "error", "{merr}");
    assert_eq!(merr["code"], "locked", "{merr}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn live_subagent_child_session_on_one_instance_does_not_hide_discovery_on_another() {
    let dir = TempDir::new();
    let script_a = dir.0.join("script-a.json");
    std::fs::write(
        &script_a,
        serde_json::to_vec(&json!({
            "modes": true,
            "turns": [
                {
                    "steps": [
                        {
                            "kind": "subagent_start",
                            "id": "sub-shared-1",
                            "title": "Helper on A",
                            "prompt": "Hold"
                        },
                        {
                            "kind": "subagent_ask",
                            "subagent": "sub-shared-1",
                            "id": "sub-ask-1",
                            "tool_kind": "read",
                            "title": "Hold subagent",
                            "raw_input": { "path": "/tmp/a" },
                            "output": "ok"
                        },
                        {
                            "kind": "subagent_end",
                            "subagent": "sub-shared-1",
                            "status": "completed"
                        },
                        { "kind": "text", "text": "done a" }
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let watch_dir_b = dir.0.join("watch-b");
    std::fs::create_dir_all(&watch_dir_b).unwrap();
    let sessions_b = watch_dir_b.join("sessions.json");
    std::fs::write(&sessions_b, "[]").unwrap();
    let script_b = dir.0.join("script-b.json");
    std::fs::write(
        &script_b,
        serde_json::to_vec(&json!({
            "list_sessions": true,
            "sessions_file": sessions_b.to_str().unwrap(),
            "turns": [{ "steps": [{ "kind": "text", "text": "done b" }] }]
        }))
        .unwrap(),
    )
    .unwrap();

    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "inst-a",
                "kind": "opencode",
                "name": "Inst A",
                "accent": "#49D7E8",
                "enabled": true,
                "program": stub_bin(),
                "config_dir": dir.0.join("inst-a-cfg").to_str().unwrap(),
                "args": ["--script", script_a.to_str().unwrap()]
            },
            {
                "id": "inst-b",
                "kind": "acp",
                "name": "Inst B",
                "accent": "#6D8191",
                "enabled": true,
                "program": stub_bin(),
                "args": ["--script", script_b.to_str().unwrap()],
                "watch_paths": [watch_dir_b.to_str().unwrap()]
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec![
        "--settings".into(),
        settings_path.to_str().unwrap().into(),
        "--discovery-debounce-ms".into(),
        "50".into(),
    ];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person_a = handshake(&lever.person);
    let mut watcher = handshake(&lever.person);
    write_frame(&mut watcher, &json!({ "op": "list", "watch": true })).unwrap();
    assert_eq!(read_reply(&mut watcher)["reply"], "list");

    let (ta, _) = send_on(&mut person_a, "inst-a", "run helper");
    let req_id = wait_for_request(&mut person_a, &ta);

    write_atomic(
        &sessions_b,
        &serde_json::to_vec(&json!([
            {
                "session_id": "sub-shared-1",
                "cwd": "/tmp",
                "title": "Independent thread on B",
                "updated_at": "2026-04-10T12:00:00Z"
            }
        ]))
        .unwrap(),
    );

    watcher.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let found_on_b = loop {
        let ev = read_frame(&mut watcher).unwrap();
        if ev["event"] == "thread-changes"
            && let Some(arr) = ev["threads"].as_array()
            && arr
                .iter()
                .any(|t| t["instance"] == "inst-b" && t["title"] == "Independent thread on B")
        {
            break true;
        }
    };
    assert!(found_on_b);

    write_frame(
        &mut person_a,
        &json!({ "op": "answer", "thread": ta, "request": req_id, "answer": "once" }),
    )
    .unwrap();
    assert_eq!(read_until(&mut person_a, |f| f["reply"] == "ok")["reply"], "ok");
    let _ = turn_events(&mut person_a, &ta, 1);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn off_instance_says_whether_its_program_is_installed_and_a_terminal_install_switches_nothing_on() {
    let dir = TempDir::new();
    let program = dir.0.join("bin/claude");
    let settings_path = dir.0.join("lever.json");
    let cfg = json!({
        "version": SETTINGS_VERSION,
        "instances": [
            {
                "id": "claude-code",
                "kind": "claude-code",
                "name": "Claude Code",
                "accent": "#D97757",
                "enabled": false,
                "program": program.to_str().unwrap(),
            }
        ]
    });
    write_atomic(&settings_path, &serde_json::to_vec_pretty(&cfg).unwrap());
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut person = handshake(&lever.person);

    write_frame(&mut person, &json!({ "op": "instances" })).unwrap();
    let before = read_reply(&mut person);
    let cc = find_instance(&before, "claude-code");
    assert_eq!(cc["state"], "off", "{before}");
    assert_eq!(
        cc["installed"], false,
        "an off instance with no program is not installed: {before}"
    );

    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(stub_bin(), &program).unwrap();

    write_frame(&mut person, &json!({ "op": "check-instances", "id": "claude-code" })).unwrap();
    let after = read_reply(&mut person);
    assert_eq!(after["reply"], "instances", "{after}");
    let cc = find_instance(&after, "claude-code");
    assert_eq!(cc["installed"], true, "the next look sees the install: {after}");
    assert_eq!(
        cc["state"], "off",
        "an install at a terminal switches nothing on: {after}"
    );
    assert_eq!(cc["enabled"], false, "{after}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

pub(super) fn antigravity_stub_instance(dir: &TempDir, script: &Path) -> Value {
    let log = dir.0.join("stub.log");
    let program = dir.0.join("agy");
    std::fs::write(
        &program,
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "1.5.28"; exit 0; fi
[ "$1" = acp ] || exit 1
shift
if [ "$EXPECT_SANDBOX" = 1 ]; then [ "$1" = --sandbox ] || exit 1; shift; fi
[ "$#" = 2 ] && [ "$1" = --gemini-dir ] && [ "$2" = "$PROFILE" ] || exit 1
exec "$STUB" --script "$SCRIPT" --log "$LOG"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let profile = dir.0.join("work profile");
    json!({
        "id": "work", "name": "Work", "kind": "antigravity", "program": program,
        "enabled": true, "config_dir": profile,
        "env": {"PROFILE": profile, "STUB": stub_bin(), "SCRIPT": script, "LOG": log}
    })
}

fn start_antigravity_stub(dir: &TempDir, script: &Path) -> RunningLever {
    let settings = dir.0.join("lever.json");
    let instance = antigravity_stub_instance(dir, script);
    write_atomic(
        &settings,
        &serde_json::to_vec(&json!({"version": SETTINGS_VERSION, "instances": [instance]})).unwrap(),
    );
    let extra = vec!["--settings".into(), settings.to_str().unwrap().into()];
    RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[])
}

#[test]
fn antigravity_discovers_a_terminal_session_in_its_own_folder_and_continues_it_after_restart() {
    let dir = TempDir::new();
    let log = dir.0.join("stub.log");
    let sessions = dir.0.join("work profile/antigravity-cli/conversations/sessions.json");
    let script = write_script(
        &dir.0,
        &json!({
            "modes":true, "mode_values":["default"], "load_session":true,
            "sessions_file":sessions, "turns":[{"steps":[{"kind":"text","text":"Two."}]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let initial = ask_lever(&mut peer, json!({"op":"list","watch":true}));
    assert_eq!(initial["threads"], json!([]));
    assert!(!log.exists());
    write_atomic(
        &sessions,
        &serde_json::to_vec(&json!([{
            "session_id":"terminal-session","cwd":"/tmp","title":"Counting",
            "updated_at":"2026-04-10T11:00:00Z",
            "history":[{"kind":"user_text","text":"Start counting"},{"kind":"text","text":"One."}]
        }]))
        .unwrap(),
    );
    let update = read_until(&mut peer, |f| {
        f["event"] == "thread-changes" && f["threads"][0]["instance"] == "work"
    });
    assert_eq!(update["threads"].as_array().unwrap().len(), 1);
    let summary = &update["threads"][0];
    assert_eq!(summary["title"], "Counting");
    assert_eq!(summary["cwd"], "/tmp");
    assert_eq!(summary["mode"], "ask-first");
    assert!(!update.to_string().contains("terminal-session"));
    let thread = summary["thread"].as_str().unwrap();
    assert!(live_log_entries(&log).iter().all(|f| f["method"] != "session/load"));
    let record = resume(&mut peer, thread);
    assert_eq!(record["turns"][0]["message"], "Start counting");
    assert_eq!(record["turns"][0]["answer"], "One.");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let (_, turn) = send(&mut peer, Some(thread), "Continue");
    assert_eq!(turn, 2);
    assert_eq!(text_of(&turn_events(&mut peer, thread, turn)), "Two.");
    let frames = live_log_entries(&log);
    let prompts: Vec<_> = frames.iter().filter(|f| f["method"] == "session/prompt").collect();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["params"]["sessionId"], "terminal-session");
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_names_the_instance_to_sign_in_to_when_opening_a_session() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "new_session_error": {"code": -32000, "message": "Authentication required"},
            "new_session_error_until": dir.0.join("signed-in"),
            "modes": true,
            "mode_values": ["default"],
            "turns": [{"steps": [{"kind": "text", "text": "Ready."}]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let expected = "Authentication required. Sign in with `crowbar-agent login --harness work`, then try again.";
    for request in [
        json!({ "op": "models", "instance": "work", "refresh": true }),
        json!({ "op": "efforts", "instance": "work", "model": "example" }),
    ] {
        let reply = ask_lever(&mut peer, request);
        assert_eq!(reply["code"], "harness-error", "{reply}");
        assert_eq!(reply["message"], expected, "{reply}");
    }
    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "instance": "work", "text": "hello", "mode": "ask-first" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    let end = events.last().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["message"], expected, "{end}");
    assert!(stub_prompts(&dir.0.join("stub.log")).is_empty());
    let status = ask_lever(&mut peer, json!({ "op": "instances" }));
    let work = find_instance(&status, "work");
    assert_eq!(work["state"], "ready");
    assert!(work["signed_in_as"].is_null());

    std::fs::write(dir.0.join("signed-in"), "").unwrap();
    let (same, turn) = send(&mut peer, Some(thread), "Try again");
    assert_eq!(same, thread);
    assert_eq!(turn, 2);
    assert_eq!(text_of(&turn_events(&mut peer, thread, turn)), "Ready.");
    let record = resume(&mut peer, thread);
    assert_eq!(record["turns"][0]["error"], expected);
    assert_eq!(record["turns"][1]["state"], "done");
    assert_eq!(stub_prompts(&dir.0.join("stub.log")), ["Try again"]);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_preserves_other_session_and_startup_errors() {
    for (stage, code, message) in [
        ("new_session_error", -32000, "No sessions today"),
        ("new_session_error", -32603, "Authentication required"),
        ("initialize_error", -32000, "Authentication required"),
    ] {
        let dir = TempDir::new();
        let script = write_script(&dir.0, &json!({ (stage): { "code": code, "message": message } }));
        let mut lever = start_antigravity_stub(&dir, &script);
        let mut peer = handshake(&lever.person);
        let reply = ask_lever(&mut peer, json!({ "op": "models", "instance": "work" }));
        assert_eq!(reply["code"], "harness-error", "{reply}");
        assert_eq!(reply["message"], message, "{reply}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn an_empty_catalog_names_the_target_on_a_failed_first_turn_and_a_cached_refusal() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({"new_session_error": {"code": -32603, "message": "No models are available"}}),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let request = json!({"op": "send", "instance": "work", "text": "hello", "cwd": dir.0});
    let sent = ask_lever(&mut peer, request.clone());
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{failed}");
    let message = failed["message"].as_str().unwrap();
    assert!(message.contains("crowbar-agent login --harness work"), "{message}");
    assert!(!message.contains("free-models"), "{message}");
    let deleted = read_until(&mut peer, |f| f["event"] == "deleted");
    assert_eq!(deleted["warning"], message);
    let models = ask_lever(&mut peer, json!({"op": "models", "instance": "work", "cwd": dir.0}));
    assert_eq!(models["models"], json!([]), "{models}");
    let refused = ask_lever(&mut peer, request);
    assert_eq!(refused["code"], "no-model", "{refused}");
    assert_eq!(refused["message"], message);
    assert_eq!(ask_lever(&mut peer, json!({"op": "list"}))["threads"], json!([]));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_names_worker_launches_and_board_actions_without_claiming_the_workers_finished() {
    let dir = TempDir::new();
    let mut steps = vec![json!({"kind":"title","title":"Two checks"})];
    for (id, name, input) in [
        (
            "launch-one",
            "invoke_subagent",
            json!({"Role":"checker","TypeName":"self","Prompt":"Check the outline."}),
        ),
        (
            "launch-two",
            "swarm",
            json!({
                "action":"add","name":"cedar","brief":"Check the table.\n<shared-selection>private text</shared-selection>",
                "internal":"private field"
            }),
        ),
        ("post", "post_message", json!({"text":"Ready."})),
        ("read", "read_board", json!({"since":1})),
        ("wait", "swarm_wait", json!({"mentions_only":true})),
        ("check", "swarm", json!({"action":"status"})),
        ("end", "swarm", json!({"action":"kill","name":"cedar"})),
    ] {
        for (update, status) in [("tool_call", "in_progress"), ("tool_call_update", "completed")] {
            steps.push(json!({"kind":"unknown","update":{
                "sessionUpdate":update,"toolCallId":id,"kind":"other","name":name,
                "title":format!("Run {name}"),"rawInput":input,"status":status
            }}));
        }
    }
    steps.push(json!({"kind":"text","text":"Ready."}));
    let script = write_script(
        &dir.0,
        &json!({"modes":true,"mode_values":["default"],"turns":[{"steps":steps}]}),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","mode":"ask-first","text":"Check both."}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    let record = resume(&mut peer, thread);
    let turn = &record["turns"][0];
    assert_eq!(turn["answer"], "Ready.");
    let expected = [
        "Start subagent · checker",
        "Add Swarm worker · cedar",
        "Post to the Swarm board",
        "Read the Swarm board",
        "Wait for the Swarm board",
        "Check Swarm status",
        "Stop Swarm worker · cedar",
    ];
    let acts = turn["acts"].as_array().unwrap();
    assert_eq!(acts.len(), expected.len());
    for (act, title) in acts.iter().zip(expected) {
        assert_eq!(act["title"], title);
        assert_eq!(act["state"], "done");
        for state in ["working", "done"] {
            assert!(
                events
                    .iter()
                    .any(|e| e["event"] == "act" && e["title"] == title && e["state"] == state)
            );
        }
    }
    assert_eq!(acts[0]["detail"], "Check the outline.");
    assert_eq!(acts[1]["detail"], "Check the table.");
    assert!(!events.iter().any(|e| e["event"] == "subagent"));
    for hidden in ["private", "launch-one", "launch-two"] {
        assert!(!record.to_string().contains(hidden));
        assert!(!json!(events).to_string().contains(hidden));
    }
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn prompt_steering_script() -> Value {
    json!({
        "agent_info":{"name":"Antigravity ACP Server","version":"1.5.29"},
        "modes":true,"mode_values":["default"],"load_session":true,
        "turns":[
            {"match":"first task","wait_for_prompt":true,"steps":[{"kind":"text","text":"One. "}]},
            {"match":"second task","wait_for_prompt":true,"steps":[{"kind":"text","text":"Two. "}]},
            {"match":"third task","steps":[{"kind":"text","text":"Three."}]},
            {"match":"keep working","steps":[{"kind":"text","text":"Working"}],"stall":true},
            {"match":"follow up","steps":[{"kind":"text","text":"Ready"}]}
        ]
    })
}

fn start_prompt_steering(dir: &TempDir, script: &Value) -> (RunningLever, std::os::unix::net::UnixStream, String) {
    let path = write_script(&dir.0, script);
    let lever = start_antigravity_stub(dir, &path);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","text":"first task","mode":"ask-first"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    read_until(&mut peer, |f| f["text"] == "One. ");
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"rename","thread":thread,"title":"Tasks"}))["reply"],
        "ok"
    );
    (lever, peer, thread)
}

#[test]
fn antigravity_steers_two_messages_into_one_turn_and_ends_only_on_the_last_prompt() {
    let dir = TempDir::new();
    let (mut lever, mut peer, thread) = start_prompt_steering(&dir, &prompt_steering_script());
    let mut sender = handshake(&lever.person);
    for text in ["second task", "third task"] {
        assert_eq!(steer(&mut sender, &thread, text)["turn"], 1);
    }
    let events = turn_events(&mut peer, &thread, 1);
    let pieces: Vec<_> = events
        .iter()
        .filter(|e| e["event"] != "queued")
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert_eq!(pieces, ["second task", "Two. ", "third task", "Three."]);
    assert_eq!(events.last().unwrap()["event"], "done");
    let record = resume(&mut peer, &thread);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["answer"], "One. Two. Three.");
    let steered_rows = turns[0]["steered"].as_array().unwrap();
    assert_eq!(steered_rows.len(), 2);
    assert!(
        steered_rows
            .iter()
            .all(|s| s["created_at"].as_i64().is_some_and(|t| t > 0))
    );
    assert_eq!(
        steered_rows
            .iter()
            .map(|s| json!({"text": s["text"], "at": s["at"], "order": s["order"]}))
            .collect::<Vec<_>>(),
        vec![
            json!({"text":"second task","at":5,"order":1}),
            json!({"text":"third task","at":10,"order":2}),
        ]
    );
    assert!(turns[0]["steered"][1]["order"].as_u64() > turns[0]["steered"][0]["order"].as_u64());
    let calls = live_log_entries(&dir.0.join("stub.log"));
    let prompts: Vec<_> = calls.iter().filter(|f| f["method"] == "session/prompt").collect();
    assert_eq!(prompts.len(), 3);
    assert!(
        prompts
            .iter()
            .all(|f| f["params"]["sessionId"] == prompts[0]["params"]["sessionId"])
    );
    assert!(
        calls
            .iter()
            .all(|f| f["method"] != "_session/steering" && f["method"] != "session/cancel")
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_can_finish_asking_a_question_across_a_prompt_handoff() {
    let dir = TempDir::new();
    let mut script = prompt_steering_script();
    script["turns"][0]["steps"] = json!([question_call(), {"kind":"text","text":"One. "}]);
    script["turns"][1] = json!({"match":"second task","steps":[question_form()]});
    let (mut lever, mut peer, thread) = start_prompt_steering(&dir, &script);
    let mut sender = handshake(&lever.person);
    steer(&mut sender, &thread, "second task");
    let request = wait_for_request(&mut peer, &thread);
    let answer = json!({"op":"answer","thread":thread,"request":request,"answer":"reply",
        "responses":{"q1":"Pear","q2":"Green"}});
    assert_eq!(ask_lever(&mut sender, answer)["reply"], "ok");
    assert_eq!(turn_events(&mut peer, &thread, 1).last().unwrap()["event"], "done");
    assert!(
        question_frames(&dir)
            .iter()
            .any(|f| { f["result"] == json!({"action":"accept","content":{"q1":"2","q2":["2"]}}) })
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_stop_reaches_the_prompt_that_took_over_a_turn_and_the_thread_can_continue() {
    let dir = TempDir::new();
    let (mut lever, mut peer, thread) = start_prompt_steering(&dir, &prompt_steering_script());
    let mut sender = handshake(&lever.person);
    steer(&mut sender, &thread, "keep working");
    read_until(&mut peer, |f| f["text"] == "Working");
    assert_eq!(
        ask_lever(&mut sender, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    assert_eq!(turn_events(&mut peer, &thread, 1).last().unwrap()["event"], "stopped");
    let (_, turn) = send(&mut peer, Some(&thread), "follow up");
    assert_eq!(turn, 2);
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Ready");
    let calls = live_log_entries(&dir.0.join("stub.log"));
    assert_eq!(calls.iter().filter(|f| f["method"] == "session/cancel").count(), 1);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_keeps_an_unconfirmed_message_without_sending_it_again_after_restart() {
    let dir = TempDir::new();
    let mut script = prompt_steering_script();
    script["steer_exits"] = json!(true);
    let (mut lever, mut peer, thread) = start_prompt_steering(&dir, &script);
    steer_ends(&mut peer, &thread, "second task", "uncertain");
    assert_eq!(
        resume(&mut peer, &thread)["turns"][0]["queued"][0]["state"],
        "uncertain"
    );
    lever.kill_and_wait();
    let mut lever = start_antigravity_stub(&dir, &write_script(&dir.0, &script));
    let mut peer = handshake(&lever.person);
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["queued"][0]["state"], "uncertain");
    let (_, turn) = send(&mut peer, Some(&thread), "follow up");
    assert_eq!(turn, 2);
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Ready");
    assert_eq!(
        stub_prompts(&dir.0.join("stub.log")),
        ["first task", "second task", "follow up"]
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_queues_messages_when_the_runtime_cannot_steer_or_the_person_has_a_request() {
    for case in ["older", "unknown", "changed", "unconfirmed", "question", "permission"] {
        let dir = TempDir::new();
        let mut script = prompt_steering_script();
        match case {
            "older" => script["agent_info"]["version"] = json!("1.4.9"),
            "unknown" => script["agent_info"]["name"] = json!("Other"),
            "unconfirmed" | "changed" => {
                let update = if case == "unconfirmed" {
                    json!({"sessionUpdate":"current_mode_update","currentModeId":"auto"})
                } else {
                    json!({"sessionUpdate":"config_option_update","configOptions":[{
                        "id":"mode","name":"Mode","type":"select","category":"mode","currentValue":"auto",
                        "options":[{"value":"default","name":"Default"},{"value":"auto","name":"Auto"}]
                    }]})
                };
                script["turns"][0]["steps"] = json!([
                    {"kind":"unknown","update":update},{"kind":"text","text":"One. "}
                ]);
            }
            "question" => {
                script["turns"][0] = json!({
                    "steps":[question_call(),question_form()],"stall":true
                });
            }
            _ => {
                script["turns"][0] = json!({
                    "steps":[{"kind":"ask","id":"cmd","title":"Print an answer","options":[
                        {"optionId":"allow","kind":"allow_once","name":"Allow"},
                        {"optionId":"deny","kind":"reject_once","name":"Deny"}
                    ]}],"stall":true
                });
            }
        }
        let path = write_script(&dir.0, &script);
        let mut lever = start_antigravity_stub(&dir, &path);
        let mut peer = handshake(&lever.person);
        let sent = ask_lever(
            &mut peer,
            json!({"op":"send","instance":"work","text":"first task","mode":"ask-first"}),
        );
        let thread = sent["thread"].as_str().unwrap();
        if matches!(case, "question" | "permission") {
            wait_for_request(&mut peer, thread);
        } else {
            read_until(&mut peer, |f| f["text"] == "One. ");
        }
        let mut sender = handshake(&lever.person);
        let queued = ask_lever(&mut sender, json!({"op":"send","thread":thread,"text":"second task"}));
        assert_eq!(queued["reply"], "queued", "{case}: {queued}");
        assert_eq!(
            ask_lever(&mut sender, json!({"op":"stop","thread":thread}))["reply"],
            "ok"
        );
        assert_eq!(turn_events(&mut peer, thread, 1).last().unwrap()["event"], "stopped");
        assert_eq!(resume(&mut peer, thread)["turns"][0]["queued"][0]["state"], "dropped");
        assert_eq!(stub_prompts(&dir.0.join("stub.log")), ["first task"]);
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

fn question_thread_title() -> Value {
    json!({"kind":"title","title":"Choosing fruit and colors"})
}

fn question_call() -> Value {
    json!({"kind":"unknown","update":{
        "sessionUpdate":"tool_call","toolCallId":"ask","kind":"other","name":"ask_question",
        "title":"Run ask_question","status":"pending"
    }})
}

fn question_form() -> Value {
    json!({"kind":"elicit","params":{
        "mode":"form","message":"The agent has 2 questions.","toolCallId":"ask",
        "requestedSchema":{"type":"object","properties":{
            "q1":{"type":"string","title":"Pick a fruit","oneOf":[
                {"const":"1","title":"Apple"},{"const":"2","title":"Pear"}
            ]},
            "q1_other":{"type":"string","title":"Other","description":"Optional free-form answer to: Pick a fruit"},
            "q2":{"type":"array","title":"Choose colors","items":{"anyOf":[
                {"const":"1","title":"Red"},{"const":"2","title":"Green"},{"const":"3","title":"Blue"}
            ]}},
            "q2_other":{"type":"string","title":"Other"}
        }}
    }})
}

fn question_frames(dir: &TempDir) -> Vec<Value> {
    std::fs::read_to_string(dir.0.join("stub.log"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn antigravity_asks_each_question_once_and_receives_choices_or_custom_text() {
    let typed = format!("{} end", "A fruit nobody listed. ".repeat(40));
    let cut: String = format!("Pick a fruit: {typed}; Choose colors: Red, Blue")
        .chars()
        .take(400)
        .chain(['…'])
        .collect();
    for (message, title, responses, content, summary, each) in [
        (
            "The agent has 2 questions.",
            "Question",
            json!({"q1":"Pear","q2":"Red, Blue"}),
            json!({"q1":"2","q2":["1","3"]}),
            "Pick a fruit: Pear; Choose colors: Red, Blue",
            ["Pear", "Red, Blue"],
        ),
        (
            "The agent has a question.",
            "Question",
            json!({"q1":"Peach","q2":"Teal, Gold"}),
            json!({"q1_other":"Peach","q2_other":"Teal, Gold"}),
            "Pick a fruit: Peach; Choose colors: Teal, Gold",
            ["Peach", "Teal, Gold"],
        ),
        (
            "The agent has 2 questions.",
            "Question",
            json!({"q1":"2","q2":"1, 3"}),
            json!({"q1_other":"2","q2_other":"1, 3"}),
            "Pick a fruit: 2; Choose colors: 1, 3",
            ["2", "1, 3"],
        ),
        (
            "Choose before the build starts",
            "Choose before the build starts",
            json!({"q1":"Pear","q2":"Red, "}),
            json!({"q1":"2","q2":["1"]}),
            "Pick a fruit: Pear; Choose colors: Red",
            ["Pear", "Red"],
        ),
        (
            "The agent has 2 questions.",
            "Question",
            json!({"q1":typed,"q2":"Red, Blue"}),
            json!({"q1_other":typed,"q2":["1","3"]}),
            cut.as_str(),
            [typed.as_str(), "Red, Blue"],
        ),
    ] {
        let dir = TempDir::new();
        let mut form = question_form();
        form["params"]["message"] = json!(message);
        let script = write_script(
            &dir.0,
            &json!({
                "modes":true,"mode_values":["default"],
                "turns":[{"steps":[question_thread_title(),question_call(),form.clone(),form]}]
            }),
        );
        let mut lever = start_antigravity_stub(&dir, &script);
        let mut peer = handshake(&lever.person);
        let sent = ask_lever(
            &mut peer,
            json!({"op":"send","instance":"work","text":"ask","mode":"ask-first"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap();
        let ask = read_until(&mut peer, |f| {
            matches!(f["event"].as_str(), Some("request" | "done" | "failed"))
        });
        assert_eq!(ask["kind"], "question", "{ask}");
        assert_eq!(ask["title"], title, "{ask}");
        assert_eq!(ask["answers"], json!([{"answer":"no","name":"Skip"}]));
        let questions = ask["questions"].as_array().unwrap();
        assert_eq!(questions.len(), 2);
        assert!(questions.iter().all(|q| q.get("answer").is_none()), "{ask}");
        assert_eq!(questions[0]["prompt"], "Pick a fruit");
        assert_eq!(questions[0]["options"][1]["label"], "Pear");
        assert_eq!(questions[0]["options"][1]["id"], "Pear");
        assert_eq!(questions[1]["multi_select"], true);
        assert_eq!(questions[1]["options"][2]["label"], "Blue");
        let mut answer = json!({"op":"answer","thread":thread,"request":ask["request"],"answer":"once"});
        assert_eq!(ask_lever(&mut peer, answer.clone())["code"], "invalid-answer");
        answer["answer"] = json!("reply");
        answer["responses"] = json!({"q1":"Apple"});
        assert_eq!(ask_lever(&mut peer, answer.clone())["code"], "invalid-answer");
        answer["responses"] = responses;
        assert_eq!(ask_lever(&mut peer, answer)["reply"], "ok");
        assert_eq!(turn_events(&mut peer, thread, 1).last().unwrap()["event"], "done");
        let frames = question_frames(&dir);
        let init = frames.iter().find(|f| f["method"] == "initialize").unwrap();
        assert_eq!(init["params"]["clientCapabilities"]["elicitation"], json!({"form":{}}));
        let results: Vec<_> = frames.iter().filter_map(|f| f.get("result")).collect();
        assert_eq!(
            results,
            [
                &json!({"action":"accept","content":content}),
                &json!({"action":"cancel"})
            ]
        );
        let saved = ask_lever(&mut peer, json!({"op":"resume","thread":thread}));
        let requests = saved["turns"][0]["requests"].as_array().unwrap();
        assert_eq!(requests.len(), 1);
        let mut answered = ask["questions"].clone();
        for (question, answer) in answered.as_array_mut().unwrap().iter_mut().zip(each) {
            question["answer"] = json!(answer);
        }
        assert_eq!(requests[0]["questions"], answered);
        assert_eq!(requests[0]["answer"], summary);
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_questions_stay_open_across_partial_updates_to_the_same_call() {
    for initially_pending in [true, false] {
        let dir = TempDir::new();
        let mut call = question_call();
        let mut steps = vec![question_thread_title()];
        if !initially_pending {
            call["update"]["status"] = json!("in_progress");
        }
        steps.push(call);
        let pending = json!({"sessionUpdate":"tool_call_update","toolCallId":"ask","status":"pending"});
        if !initially_pending {
            steps.push(json!({"kind":"unknown","update":pending}));
        }
        let mut form = question_form();
        form["updates"] = json!([
            pending,
            {"sessionUpdate":"tool_call_update","toolCallId":"ask","kind":"other","status":"in_progress"},
            {"sessionUpdate":"tool_call_update","toolCallId":"ask","title":"Still waiting"}
        ]);
        steps.push(form);
        let script = write_script(
            &dir.0,
            &json!({"modes":true,"mode_values":["default"],"turns":[{"steps":steps}]}),
        );
        let mut lever = start_antigravity_stub(&dir, &script);
        let mut peer = handshake(&lever.person);
        let sent = ask_lever(
            &mut peer,
            json!({"op":"send","instance":"work","text":"ask","mode":"ask-first"}),
        );
        let thread = sent["thread"].as_str().unwrap();
        let id = wait_for_request(&mut peer, thread);
        let update = read_until(&mut peer, |f| f["title"] == "Still waiting" || f["event"] == "request");
        assert_eq!(update["title"], "Still waiting", "{update}");
        let reply = ask_lever(
            &mut peer,
            json!({
                "op":"answer","thread":thread,"request":id,"answer":"reply","responses":{"q1":"Pear","q2":"Blue"}
            }),
        );
        assert_eq!(reply["reply"], "ok", "{reply}");
        assert_eq!(turn_events(&mut peer, thread, 1).last().unwrap()["event"], "done");
        assert!(question_frames(&dir).iter().any(|f| f["result"]
            == json!({
                "action":"accept","content":{"q1":"2","q2":["3"]}
            })));
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_questions_cancel_on_skip_stop_withdrawal_or_an_ended_prompt_or_call() {
    for how in [
        "skip",
        "stop",
        "withdraw",
        "finish",
        "completed",
        "failed",
        "name",
        "kind",
    ] {
        let dir = TempDir::new();
        let mut form = question_form();
        form["withdraw"] = json!(how == "withdraw");
        form["finish"] = json!(how == "finish");
        let change = match how {
            "completed" | "failed" => Some(("status", how)),
            "name" => Some(("name", "other_tool")),
            "kind" => Some(("kind", "execute")),
            _ => None,
        };
        if let Some((key, value)) = change {
            form["updates"] = json!([{"sessionUpdate":"tool_call_update","toolCallId":"ask",key:value}]);
        }
        let script = write_script(
            &dir.0,
            &json!({
                "modes": true, "mode_values":["default"],
                "turns":[{"match":"ask","steps":[question_thread_title(),question_call(),form],"stall":how=="stop"},
                         {"steps":[{"kind":"text","text":"Ready"}]}]
            }),
        );
        let mut lever = start_antigravity_stub(&dir, &script);
        let mut peer = handshake(&lever.person);
        let sent = ask_lever(
            &mut peer,
            json!({"op":"send","instance":"work","text":"ask","mode":"ask-first"}),
        );
        let thread = sent["thread"].as_str().unwrap();
        let id = wait_for_request(&mut peer, thread);
        let skip = json!({"op":"answer","thread":thread,"request":id,"answer":"no"});
        match how {
            "skip" => assert_eq!(ask_lever(&mut peer, skip.clone())["reply"], "ok"),
            "stop" => assert_eq!(
                ask_lever(&mut peer, json!({"op":"stop","thread":thread}))["reply"],
                "ok"
            ),
            _ => {}
        }
        let events = turn_events(&mut peer, thread, 1);
        let state = if how == "skip" { "answered" } else { "withdrawn" };
        assert!(
            events
                .iter()
                .any(|f| f["event"] == "request" && f["request"] == id && f["state"] == state),
            "{how}: {events:?}"
        );
        assert_eq!(
            events.last().unwrap()["event"],
            if how == "stop" { "stopped" } else { "done" }
        );
        assert_eq!(ask_lever(&mut peer, skip)["code"], "no-request");
        let (_, turn) = send(&mut peer, Some(thread), "again");
        assert_eq!(text_of(&turn_events(&mut peer, thread, turn)), "Ready");
        assert_eq!(resume(&mut peer, thread)["title"], "Choosing fruit and colors", "{how}");
        assert_eq!(stub_prompts(&dir.0.join("stub.log")), ["ask", "again"], "{how}");
        let frames = question_frames(&dir);
        let results: Vec<_> = frames.iter().filter_map(|f| f.get("result")).collect();
        assert_eq!(results, [&json!({"action":"cancel"})], "{how}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_declines_unrelated_private_or_unsupported_forms_without_recording_an_answer() {
    let dir = TempDir::new();
    let mut unrecognized = question_call();
    unrecognized["update"]["name"] = json!("another_tool");
    let mut private = question_form();
    private["params"]["requestedSchema"]["properties"]["q2_other"]["writeOnly"] = json!(true);
    let mut other_session = question_form();
    other_session["params"]["sessionId"] = json!("unrelated");
    let mut other_call = question_form();
    other_call["params"]["toolCallId"] = json!("unrelated");
    let mut auth = question_form();
    auth["params"]["requestId"] = json!(1);
    let url = json!({"kind":"elicit","params":{
        "mode":"url","url":"https://example.org/","message":"Use the browser","elicitationId":"one","toolCallId":"ask"
    }});
    let mut completed = question_call();
    completed["update"]["sessionUpdate"] = json!("tool_call_update");
    completed["update"]["status"] = json!("completed");
    let steps = [
        question_thread_title(),
        unrecognized,
        question_form(),
        question_call(),
        private,
        question_call(),
        other_session,
        other_call,
        auth,
        url,
        completed,
        question_form(),
    ];
    let script = write_script(
        &dir.0,
        &json!({
            "modes":true,"mode_values":["default"],
            "turns":[{"steps":steps},{"steps":[question_form()]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","text":"ask","mode":"ask-first"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    for turn in 1..=2 {
        if turn == 2 {
            send(&mut peer, Some(thread), "again");
        }
        let events = turn_events(&mut peer, thread, turn);
        assert_eq!(events.last().unwrap()["event"], "done");
        assert!(events.iter().all(|f| f["event"] != "request"));
    }
    let frames = question_frames(&dir);
    let results: Vec<_> = frames.iter().filter_map(|f| f.get("result")).collect();
    assert_eq!(results, vec![&json!({"action":"cancel"}); 8]);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn other_acp_harnesses_do_not_advertise_or_answer_question_forms() {
    let dir = TempDir::new();
    let log = dir.0.join("stub.log");
    let script = write_script(&dir.0, &json!({"turns":[{"steps":[question_call(),question_form()]}]}));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&log), None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "ask");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    assert!(events.iter().all(|f| f["event"] != "request"));
    let frames = question_frames(&dir);
    let init = frames.iter().find(|f| f["method"] == "initialize").unwrap();
    assert!(init["params"]["clientCapabilities"].get("elicitation").is_none());
    assert!(frames.iter().any(|f| f["error"]["code"] == -32601));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_shows_the_command_and_the_warning_on_the_choice_that_carries_it() {
    for (name, choice, option_id, end) in [
        (" Always allow\n", "no", "reject", "stopped"),
        (" ", "always", "remember", "done"),
    ] {
        let dir = TempDir::new();
        let command = "printf ready\nprintf done";
        let script = write_script(
            &dir.0,
            &json!({
                "modes": true, "mode_values": ["default"],
                "turns": [{"steps": [{"kind":"title","title":"Printing a message"}, {
                    "kind": "ask", "id": "call-1", "title": "Print a message",
                    "raw_input": {"CommandLine": command, "toolSummary": "Short summary"},
                    "options": [
                        {"optionId": "once", "kind": "allow_once", "name": "Allow"},
                        {"optionId": "remember", "kind": "allow_always", "name": name,
                         "_meta": {"agy.security.warning": {
                             "title": "Remember this choice?", "message": "A later command could run without asking.",
                             "internal": "not a message"
                         }}},
                        {"optionId": "reject", "kind": "reject_once", "name": "Deny"}
                    ]
                }]}]
            }),
        );
        let mut lever = start_antigravity_stub(&dir, &script);
        let mut peer = handshake(&lever.person);
        let sent = ask_lever(
            &mut peer,
            json!({"op":"send","instance":"work","text":"print","mode":"ask-first"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap();
        let request = read_until(&mut peer, |f| f["event"] == "request");
        assert_eq!(request["kind"], "command");
        assert_eq!(request["detail"], command);
        assert_eq!(
            request["answers"],
            json!([
                {"answer":"once","name":"Allow"},
                {"answer":"always","name":"Always allow\nA later command could run without asking."},
                {"answer":"no","name":"Deny"}
            ])
        );
        let answered = ask_lever(
            &mut peer,
            json!({
                "op":"answer", "thread":thread, "request":request["request"], "answer":choice
            }),
        );
        assert_eq!(answered["reply"], "ok");
        let events = turn_events(&mut peer, thread, 1);
        assert_eq!(events.last().unwrap()["event"], end);
        assert_eq!(stub_heard(&dir.0.join("stub.log")), [option_id]);
        let resumed = ask_lever(&mut peer, json!({"op":"resume","thread":thread}));
        assert_eq!(resumed["title"], "Printing a message");
        let saved = &resumed["turns"][0]["requests"][0];
        assert_eq!(saved["detail"], command);
        assert_eq!(saved["answers"], request["answers"]);
        assert_eq!(saved["answer"], choice);
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn antigravity_uses_its_profile_and_translates_modes_in_both_directions() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "mode_values": ["default", "accept-edits", "auto", "plan", "unknown"],
            "mode_update_first": true,
            "models": [{"id": "example", "name": "Example", "efforts": ["low", "high"]}],
            "turns": [{"steps": [{"kind": "text", "text": "Hello."}]}]
        }),
    );
    let log = dir.0.join("stub.log");
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let catalog = ask_lever(&mut peer, json!({"op":"models","instance":"work"}));
    assert_eq!(catalog["models"][0]["id"], "example", "{catalog}");
    assert_eq!(
        catalog["modes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["ask-first", "accept-edits", "auto", "plan", "full-access"]
    );
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","text":"hello","mode":"plan","effort":"high"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(text_of(&events), "Hello.", "{events:?}");
    let changed = ask_lever(&mut peer, json!({"op":"set-mode","thread":thread,"mode":"ask-first"}));
    assert_eq!(changed["reply"], "mode-set", "{changed}");
    for (mode, reported) in [("full-access", "accept-edits"), ("accept-edits", "accept-edits")] {
        let changed = ask_lever(&mut peer, json!({"op":"set-mode","thread":thread,"mode":mode}));
        assert_eq!(changed["reply"], "mode-set", "{changed}");
        assert_eq!(resume(&mut peer, thread)["mode"], mode);
        assert_eq!(stub_modes_set(&log).last().unwrap(), reported);
    }
    assert_eq!(
        stub_modes_set(&log),
        ["plan", "default", "accept-edits", "accept-edits"]
    );
    assert_eq!(stub_config_set(&log, "effort"), ["high"]);
    let status = ask_lever(&mut peer, json!({"op":"check-instances", "id":"work"}));
    let work = find_instance(&status, "work");
    assert_eq!(work["state"], "ready");
    assert_eq!(work["version"], "1.5.28");
    assert!(work["signed_in_as"].is_null());
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_does_not_send_a_prompt_when_the_harness_cannot_confirm_the_mode() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "models": [{"id": "example", "name": "Example"}],
            "turns": [{"steps": [{"kind": "text", "text": "Unexpected prompt"}]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","mode":"ask-first","text":"hello"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let end = read_until(&mut peer, |event| {
        event["event"] == "failed" || event["event"] == "done"
    });
    assert_eq!(end["event"], "failed", "{end}");
    assert!(stub_prompts(&dir.0.join("stub.log")).is_empty());
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_does_not_send_a_title_prompt_in_an_unattended_auto_session() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "mode_values": ["auto", "default"],
            "models": [{"id": "example", "name": "Example"}],
            "turns": [{"steps": [{"kind": "text", "text": "An answer"}]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","text":"hello","mode":"ask-first"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(text_of(&events), "An answer", "{events:?}");
    let requested = ask_lever(&mut peer, json!({"op":"regenerate-title","thread":thread}));
    assert_eq!(requested["reply"], "ok");
    wait_until("the title run to finish", || {
        ask_lever(&mut peer, json!({"op":"list"}))["threads"][0]["titling"] != true
    });
    assert_eq!(stub_prompts(&dir.0.join("stub.log")).len(), 1);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_reconfirms_the_mode_after_a_model_reply_omits_it() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true, "mode_values": ["plan", "default"], "partial_config_replies": true,
            "models": [{"id": "one", "name": "One"}, {"id": "two", "name": "Two"}],
            "turns": [{"steps": [{"kind": "text", "text": "Hello."}]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","model":"two","mode":"plan","text":"hello"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, sent["thread"].as_str().unwrap(), 1);
    assert_eq!(text_of(&events), "Hello.", "{events:?}");
    assert_eq!(stub_modes_set(&dir.0.join("stub.log")), ["plan"]);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn opencode_gets_a_pending_result_then_one_private_follow_up_after_the_tool_exits() {
    use std::os::unix::fs::DirBuilderExt;

    let dir = TempDir::new();
    let runtime = TempDir(Path::new("/dev/shm").join(dir.0.file_name().unwrap()));
    std::fs::DirBuilder::new().mode(0o700).create(&runtime.0).unwrap();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {"match":"Pair the tablet","steps":[{"kind":"mcp_call","id":"pair","tool":"request_secret",
                    "arguments":{"label":"Device code","reason":"Connect the tablet","timeoutMs":25},
                    "reply":"{mcp_result}"}]},
                {"match":"Private input provided for turn 1.","steps":[{"kind":"text","text":"Paired."}]}
            ]
        }),
    );
    let log = dir.0.join("stub.log");
    let lever = Stub::opencode(&script).log(&log).start_with_env(
        &dir.0,
        my_uid(),
        &[("XDG_RUNTIME_DIR", runtime.0.to_str().unwrap())],
    );
    let mut peer = handshake(&lever.person);
    let mut person = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Pair the tablet");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let pending: Value = serde_json::from_str(&text_of(&events)).unwrap();
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["label"], "Device code");
    let card = &resume(&mut person, &thread)["turns"][0]["requests"][0];
    assert_eq!(card["state"], "waiting");
    assert_eq!(card["request"], pending["request"]);
    assert_eq!(card["secret"]["expires_at"], pending["expires_at"]);
    let sample = "example-tablet-code";
    let answer = ask_lever(
        &mut person,
        json!({
            "op":"answer-secret","thread":thread,"request":card["request"],"values":{"secret":sample},
        }),
    );
    assert_eq!(answer["reply"], "ok");
    let mut order = Vec::new();
    let mut follow_up = Vec::new();
    let mut done = false;
    peer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    read_until(&mut peer, |event| {
        if event["thread"] != thread {
            return false;
        }
        if event["event"] == "request" && event["request"] == card["request"] {
            assert!(event.get("secret").is_none());
            assert!(!event.to_string().contains(sample) && !event.to_string().contains("crowbar-lever/secrets/"));
            order.push(event["answer"].as_str().unwrap().to_owned());
        }
        if event["turn"] == turn + 1 {
            if event["event"] == "message" {
                order.push(event["origin"].as_str().unwrap().to_owned());
            }
            done |= event["event"] == "done";
            follow_up.push(event.clone());
        }
        done && order.iter().any(|state| state == "provided")
    });
    assert_eq!(order, ["submitted", "private-input", "provided"]);
    assert_eq!(text_of(&follow_up), "Paired.");
    let history = resume(&mut person, &thread);
    assert_eq!(history["turns"].as_array().unwrap().len(), 2);
    assert_eq!(history["turns"][1]["origin"], "private-input");
    assert_eq!(history["turns"][0]["requests"][0]["answer"], "provided");
    for public in [history, Value::Array(follow_up)] {
        let text = public.to_string();
        assert!(!text.contains(sample) && !text.contains("crowbar-lever/secrets/"));
    }
    let prompts = stub_prompts(&log);
    assert_eq!(
        prompts.iter().filter(|p| p.contains("crowbar-lever/secrets/")).count(),
        1
    );
    assert!(prompts.iter().all(|p| !p.contains(sample)));
}

#[test]
fn antigravity_ask_first_goes_directly_to_one_private_request() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes":true, "mode_values":["default","plan"],
            "models":[{"id":"one","name":"One"}],
            "turns":[{"steps":[{"kind":"mcp_call","id":"login","tool":"request_secret",
                "arguments":{"label":"Device code","reason":"Pair the tablet"}}]}]
        }),
    );
    let lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let mut person = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","mode":"ask-first","text":"Pair"}),
    );
    assert_eq!(sent["reply"], "sent");
    let thread = sent["thread"].as_str().unwrap();
    let request = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("request" | "done" | "failed" | "interrupted"))
    });
    assert_eq!(request["kind"], "request_secret");
    assert_eq!(request["secret"]["reason"], "Pair the tablet");
    let reply = ask_lever(
        &mut person,
        json!({"op":"answer-secret","thread":thread,"request":request["request"],"values":null}),
    );
    assert_eq!(reply["reply"], "ok");
    assert_eq!(turn_events(&mut peer, thread, 1).last().unwrap()["event"], "done");
    let history = resume(&mut peer, thread);
    let requests = history["turns"][0]["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["answer"], "declined");
}

#[test]
fn antigravity_starts_in_auto_and_respects_a_full_access_default() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true, "mode_values": ["default", "accept-edits", "auto", "plan"],
            "models": [{"id": "one", "name": "One"}],
            "turns": [{"steps": [{"kind": "text", "text": "Hello."}]}, {"steps": [{"kind": "text", "text": "Again."}]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let first = ask_lever(&mut peer, json!({"op":"send","instance":"work","text":"hello"}));
    let id = first["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut peer, id, 1).last().unwrap()["event"], "done");
    assert_eq!(resume(&mut peer, id)["mode"], "auto");
    for new_thread in [
        json!({"mode":"full-access"}),
        json!({"instance":"work","mode":"full-access"}),
    ] {
        let saved = ask_lever(&mut peer, json!({"op":"set-new-thread","new_thread":new_thread}));
        assert_eq!(saved["reply"], "new-thread", "{saved}");
        let sent = ask_lever(&mut peer, json!({"op":"send","instance":"work","text":"hello"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap();
        let events = turn_events(&mut peer, thread, 1);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(resume(&mut peer, thread)["mode"], "full-access");
    }
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn antigravity_resumes_after_restart_only_in_the_original_folder() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true, "mode_values": ["default", "plan"], "load_session": true,
            "models": [{"id": "one", "name": "One"}],
            "turns": [{"steps": [{"kind": "text", "text": "Hello."}]}]
        }),
    );
    let mut lever = start_antigravity_stub(&dir, &script);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","mode":"ask-first","text":"hello"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(text_of(&events), "Hello.", "{events:?}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let settings = dir.0.join("lever.json");
    let extra = vec!["--settings".into(), settings.to_str().unwrap().into()];
    let log = dir.0.join("stub.log");
    let original = live_log_entries(&log)
        .into_iter()
        .find(|v| v["method"] == "session/prompt")
        .unwrap();
    let session = original["params"]["sessionId"].as_str().unwrap();
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"again"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    let events = turn_events(&mut peer, thread, 2);
    assert_eq!(text_of(&events), "Hello.", "{events:?}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(
        live_log_entries(&log)
            .iter()
            .any(|v| v["method"] == "session/load" && v["params"]["sessionId"] == session)
    );
    std::fs::rename(&log, dir.0.join("original.log")).unwrap();

    let mut cfg: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    let work = cfg["instances"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|i| i["id"] == "work")
        .unwrap();
    let other = json!(dir.0.join("other"));
    work["config_dir"] = other.clone();
    work["env"]["PROFILE"] = other;
    write_atomic(&settings, &serde_json::to_vec(&cfg).unwrap());
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let mut peer = handshake(&lever.person);
    let reply = ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"continue"}));
    let result = if reply["reply"] == "sent" {
        turn_events(&mut peer, thread, 3).pop().unwrap()
    } else {
        reply
    };
    assert!(
        result["message"]
            .as_str()
            .is_some_and(|m| m.contains("settings folder")),
        "{result}"
    );
    assert!(!live_log_entries(&log).iter().any(|v| v["method"] == "session/load"));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn renaming_a_harness_updates_the_watchers_of_its_threads() {
    let dir = TempDir::new();
    let settings_path = dir.0.join("cfg/crowbaros/lever.json");
    let extra = vec!["--settings".into(), settings_path.to_str().unwrap().into()];
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &extra, &[]);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "INSERT INTO threads (id,harness_name,mode,title,cwd,harness_instance,created_at,updated_at) VALUES
        ('local','OpenCode','ask-first','Local','/tmp','claude-code',1,2),
        ('other','OpenCode','ask-first','Other','/tmp','opencode',1,2),
        ('older','OpenCode','ask-first','Older','/tmp','claude-code',1,1);
        INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
        SELECT id,1,'Question','Answer','done',1,2 FROM threads;",
    )
    .unwrap();
    let mut watcher = handshake(&lever.surface);
    let initial = ask_lever(&mut watcher, json!({"op":"list","watch":true}));
    assert_eq!(initial["threads"].as_array().unwrap().len(), 3);
    let mut person = handshake(&lever.person);
    let snapshot = ask_lever(&mut person, json!({"op":"instances"}));
    let mut instance = find_instance(&snapshot, "claude-code").clone();
    instance["name"] = json!("Work");
    assert_eq!(
        ask_lever(&mut person, json!({"op":"update-instance","instance":instance}))["reply"],
        "instance"
    );
    assert_eq!(
        ask_lever(&mut person, json!({"op":"mark-unread","thread":"other"}))["reply"],
        "ok"
    );
    let change = read_frame(&mut watcher).unwrap();
    assert_eq!(change["event"], "thread-changes");
    let threads = change["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0]["thread"], "local");
    assert_eq!(threads[1]["thread"], "older");
    assert!(threads.iter().all(|t| t["harness_name"] == "Work"));
    let unrelated = read_frame(&mut watcher).unwrap();
    assert_eq!(unrelated["threads"][0]["thread"], "other");

    db.execute_batch("ALTER TABLE threads RENAME COLUMN harness_instance TO missing_instance")
        .unwrap();
    instance["name"] = json!("Writing");
    assert_eq!(
        ask_lever(&mut person, json!({"op":"update-instance","instance":instance}))["reply"],
        "instance"
    );
    assert_eq!(ask_lever(&mut person, json!({"op":"status"}))["reply"], "status");
    db.execute_batch("ALTER TABLE threads RENAME COLUMN missing_instance TO harness_instance")
        .unwrap();
    assert_eq!(
        ask_lever(&mut person, json!({"op":"seen","thread":"other"}))["reply"],
        "ok"
    );
    let recovered = read_frame(&mut watcher).unwrap();
    assert_eq!(recovered["event"], "threads", "{recovered}");
    let rows = recovered["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().filter(|t| t["harness_name"] == "Writing").count(), 2);
    lever.kill_and_wait();
}

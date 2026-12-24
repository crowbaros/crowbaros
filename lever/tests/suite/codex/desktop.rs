use super::*;
use crate::common::fake_fulcrum::FakeFulcrum;
use crate::common::{wait_until, wait_within};
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn start_desktop(dir: &Path, calls: Value, locked: bool) -> (FakeFulcrum, RunningLever, UnixStream, String) {
    start_desktop_with(dir, calls, locked, &[])
}

fn start_desktop_with(
    dir: &Path,
    calls: Value,
    locked: bool,
    options: &[&str],
) -> (FakeFulcrum, RunningLever, UnixStream, String) {
    start_desktop_among(dir, calls, locked, options, Vec::new())
}

pub(super) fn start_desktop_among(
    dir: &Path,
    calls: Value,
    locked: bool,
    options: &[&str],
    others: Vec<Value>,
) -> (FakeFulcrum, RunningLever, UnixStream, String) {
    let fulcrum = FakeFulcrum::start(dir, vec![]);
    let root = dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    {
        let mut state = fulcrum.state.lock().unwrap();
        state.simulated_cgroups = Some(root.clone());
        state.locked = locked;
    }
    let bin = dir.join("crowbar");
    fs::write(
        &bin,
        r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
if sys.argv[1] == "describe":
    print(json.dumps({"schema_version": 1, "actions": [{
        "thing": "apps", "act": "start", "mutates": True, "needs_root": False,
        "summary": "Start an app", "description": "Start an app",
        "input_schema": {"type": "object", "properties": {"id": {"type": "string"}}},
        "output_schema": {"type": "object"}
    }]}))
else:
    assert sys.argv[1:] == ["apps", "start", "--json", "--input", "-"]
    assert json.load(sys.stdin) == {"id": "sample.desktop"}
    assert not any(k.startswith("CROWBAR_MCP_") for k in os.environ)
    owner = os.environ["CROWBAR_THREAD_ID"]
    socket = os.environ["WAYLAND_DISPLAY"]
    root = Path(__file__).parent
    assert (root / "groups" / "threads" / owner / "cgroup.procs").read_text().strip() == "0"
    (root / "launched").write_text(json.dumps([owner, socket]))
    print(json.dumps({"started": True}))
"#,
    )
    .unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.join("full"), "").unwrap();
    fs::write(dir.join("workspace"), "example").unwrap();
    fs::write(dir.join("desktop-calls"), calls.to_string()).unwrap();
    let file = dir.join("settings.json");
    let mut instances = vec![
        codex_instance("fixture", "Fixture", dir),
        codex_instance("other", "Other", dir),
    ];
    instances.extend(others);
    fs::write(
        &file,
        json!({"version":1,"instances":instances,"new_thread":{}}).to_string(),
    )
    .unwrap();
    let mut args = vec![
        "--settings".into(),
        file.display().to_string(),
        "--cgroup-dir".into(),
        root.display().to_string(),
        "--fulcrum-wayland-socket".into(),
        fulcrum.socket.display().to_string(),
    ];
    args.extend(options.iter().map(|&option| option.to_owned()));
    let lever = RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &args,
        &[("CROWBAR_BIN", bin.to_str().unwrap())],
    );
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    crate::claude_code::wait_for_instance_state(&mut peer, "fixture", "signed-in");
    crate::claude_code::wait_for_instance_state(&mut peer, "other", "signed-in");
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir,"instance":"fixture","text":"Private parent question"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 1)), "answered");
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":dir}));
    (fulcrum, lever, peer, parent)
}

pub(super) fn assignment(parent: &str) -> Value {
    let mut request = review(parent, "desktop", "Open the sample app.");
    request["op"] = json!("desktop");
    request
}

pub(crate) fn exercise_desktop_example(mut request: Value) -> Value {
    let dir = TempDir::new();
    let (_fulcrum, lever, mut peer, parent) = start_desktop(&dir.0, json!([]), false);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    request["thread"] = json!(parent);
    request["instance"] = json!("fixture");
    request["model"] = json!("fixture");
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "desktop-accepted", "{receipt}");
    assert_eq!(review_ended(&mut watcher, &receipt)["state"], "done");
    receipt
}

#[test]
fn a_review_brief_cannot_turn_on_desktop_access() {
    let dir = TempDir::new();
    let (fulcrum, lever, mut peer, parent) = start_desktop(&dir.0, json!([]), false);
    fs::remove_file(dir.0.join("desktop-calls")).unwrap();
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let request = review(&parent, "desktop", "Open the sample app.");
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "review-accepted", "{receipt}");
    let child = receipt["child"].as_str().unwrap();
    assert_eq!(review_ended(&mut watcher, &receipt)["state"], "done");
    assert_eq!(resume(&mut peer, child)["turns"][0]["origin"], "review");
    assert!(!fulcrum.state.lock().unwrap().thread_socket_paths.contains_key(child));
    assert!(!dir.0.join("launched").exists());
    let changed = call(&mut peer, assignment(&parent));
    assert_eq!(changed["code"], "invalid-request", "{changed}");
    assert!(changed["message"].as_str().unwrap().contains("different task"));
}

#[test]
fn a_desktop_child_has_only_its_own_bridge_and_cannot_borrow_the_parent_or_a_share() {
    let dir = TempDir::new();
    let (fulcrum, lever, mut peer, parent) = start_desktop(
        &dir.0,
        json!([
            {"name":"desktop_context","arguments":{}},
            {"name":"desktop_context","caller":"absent","arguments":{}},
            {"name":"desktop_context","caller":"foreign","arguments":{}},
            {"name":"run_as_root","arguments":{}},
            {"name":"read_clipboard","arguments":{}},
            {"name":"capture","arguments":{"id":"0x1"}},
            {"name":"click","arguments":{"id":"0x2","x":1,"y":2}},
            {"name":"apps_start","arguments":{"id":"sample.desktop","for":"person"}},
            {"name":"wait","arguments":{"on":"file_changed","path":"example"}},
            {"name":"delegate","arguments":{}},
            {"name":"task_messages","arguments":{}},
            {"name":"task_message","arguments":{"key":"a","to":"parent","text":"Hello"}}
        ]),
        false,
    );
    {
        let mut state = fulcrum.state.lock().unwrap();
        state.thread_allowances = Some(true);
        state.window_owners.insert("0x1".into(), parent.clone());
    }
    fulcrum.open_window("0x1", "sample", "Parent window", 0);
    fulcrum.open_window("0x2", "sample", "Person window", 1);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, assignment(&parent));
    assert_eq!(receipt["reply"], "desktop-accepted", "{receipt}");
    assert_eq!(call(&mut peer, assignment(&parent)), receipt);
    let child = receipt["child"].as_str().unwrap();
    let task = review_ended(&mut watcher, &receipt);
    let record = resume(&mut peer, child);
    assert_eq!(task["state"], "done", "{task} {record}");
    assert_eq!(task["kind"], "desktop");
    assert_eq!(record["parent"]["kind"], "desktop");
    assert_eq!(record["turns"][0]["origin"], "desktop");
    assert_eq!(record["mode"], "read-only+never");
    for private in [
        "Private parent question",
        "Parent window",
        "Person window",
        "CROWBAR_MCP",
    ] {
        assert!(!record.to_string().contains(private));
    }
    let result: Value = serde_json::from_str(record["turns"][0]["answer"].as_str().unwrap()).unwrap();
    assert!(
        result["tools"].as_array().unwrap().iter().all(|name| ![
            "delegate",
            "run_as_root",
            "task_message",
            "task_messages"
        ]
        .contains(&name.as_str().unwrap()))
    );
    let replies = result["replies"].as_array().unwrap();
    assert_eq!(replies[0]["locked"], false, "{replies:?}");
    assert_eq!(replies[0]["windows"], json!([]));
    assert_eq!(replies.len(), 12);
    for reply in &replies[5..7] {
        assert!(
            reply["error"].as_str().unwrap().contains("outside the assignment"),
            "{reply}"
        );
    }
    assert!(fulcrum.state.lock().unwrap().input.is_empty());
    assert!(
        replies[1..].iter().all(|reply| reply["error"].is_string()),
        "{replies:?}"
    );
    assert!(!dir.0.join("launched").exists());
    let events = turn_events(&mut watcher, &parent, 2);
    assert!(events.iter().any(|e| {
        e["origin"] == "task-result"
            && e["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("Desktop results for turn 1."))
    }));
    fs::remove_file(dir.0.join("desktop-calls")).unwrap();
    let mut continuation = review(&parent, "again", "Check the sample.");
    continuation["op"] = json!("research");
    continuation["reuse_child"] = json!(child);
    let reuse = call(&mut peer, continuation);
    assert_eq!(reuse["code"], "refused", "{reuse}");
    let follow = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"What did you see?"}),
    );
    assert_eq!(follow["reply"], "sent", "{follow}");
    let events = turn_events(&mut peer, child, 2);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(
        fs::read_to_string(dir.0.join("review-sessions")).unwrap(),
        "thread/start\nthread/resume\n"
    );
}

fn ask_to_start(peer: &mut UnixStream, child: &str) -> Value {
    ask_to_start_within(std::time::Duration::from_secs(30), peer, child)
}

pub(super) fn ask_to_start_within(limit: std::time::Duration, peer: &mut UnixStream, child: &str) -> Value {
    let mut request = Value::Null;
    wait_within(limit, "the child to ask before launching its app", || {
        let record = resume(peer, child);
        let turn = &record["turns"][0];
        assert!(turn["ended"].is_null(), "{turn}");
        request = turn["requests"][0].clone();
        request["state"] == "waiting"
    });
    assert!(request.to_string().contains("sample.desktop"), "{request}");
    json!({"op":"answer","thread":child,"request":request["request"],"answer":"once"})
}

#[test]
fn a_task_waits_for_its_bridge_to_start_and_fails_if_the_bridge_does() {
    for order in ["before", "after", "failed"] {
        let dir = TempDir::new();
        let calls = json!([{"name":"desktop_context","arguments":{}}]);
        let (_fulcrum, lever, mut peer, parent) = start_desktop(&dir.0, calls, false);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        fs::write(dir.0.join("slow-bridge"), order).unwrap();
        let receipt = call(&mut peer, assignment(&parent));
        let child = receipt["child"].as_str().unwrap();
        if order != "before" {
            wait_until("the bridge to be starting", || dir.0.join("bridge-starting").exists());
            std::thread::sleep(std::time::Duration::from_millis(200));
            let record = resume(&mut peer, child);
            assert_eq!(record["turns"][0]["state"], "working", "{order} {record}");
            assert!(!dir.0.join("reviews").exists());
            fs::write(dir.0.join("start-bridge"), "").unwrap();
        }
        let task = review_ended(&mut watcher, &receipt);
        if order == "failed" {
            assert_eq!(task["state"], "failed", "{task}");
            assert!(task["error"].as_str().unwrap().contains("desktop tools"), "{task}");
            assert!(!dir.0.join("reviews").exists());
        } else {
            assert_eq!(task["state"], "done", "{order} {task}");
        }
    }
}

#[test]
fn the_childs_app_wait_pointer_and_keyboard_stay_on_its_socket_and_yield_to_the_person() {
    let dir = TempDir::new();
    let (fulcrum, mut lever, mut peer, parent) = start_desktop(
        &dir.0,
        json!([
            {"name":"apps_start","arguments":{"id":"sample.desktop"}},
            {"name":"wait","arguments":{"on":"window_opened","timeout_ms":30000}},
            {"name":"desktop_context","arguments":{}},
            {"name":"click","arguments":{"id":"0x3","x":20,"y":10}},
            {"name":"type","arguments":{"id":"opened-window","text":"sample"}},
            {"name":"key","arguments":{"id":"opened-window","key":"Return"}}
        ]),
        true,
    );
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, assignment(&parent));
    assert_eq!(receipt["reply"], "desktop-accepted", "{receipt}");
    let child = receipt["child"].as_str().unwrap();
    let answer = ask_to_start(&mut peer, child);
    let inspect = json!({"op":"guidance","thread":child});
    let working = call(&mut peer, inspect.clone())["capabilities"].clone();
    let procs = dir.0.join("groups/threads").join(child).join("cgroup.procs");
    assert_eq!(fs::read_to_string(&procs).unwrap().trim(), "0");
    fs::write(&procs, "").unwrap();
    assert!(!dir.0.join("launched").exists());
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
    wait_until("launch in the child's group", || dir.0.join("launched").exists());
    let launched: Value = serde_json::from_str(&fs::read_to_string(dir.0.join("launched")).unwrap()).unwrap();
    assert_eq!(launched, json!([child, fulcrum.thread_socket_path(child)]));
    assert_ne!(launched[1], json!(fulcrum.thread_socket_path(&parent)));
    {
        let mut state = fulcrum.state.lock().unwrap();
        state.window_owners.insert("0x2".into(), parent.clone());
        state.window_owners.insert("0x3".into(), child.into());
        state.step_in_after = Some(2);
    }
    fulcrum.open_window("0x1", "sample", "Unrelated", 1);
    fulcrum.open_window("0x2", "sample", "Parent", 0);
    fulcrum.wait_thread_told(child);
    fulcrum.open_window("0x3", "sample", "Mine", 0);
    let task = review_ended(&mut watcher, &receipt);
    let record = resume(&mut peer, child);
    assert_eq!(task["state"], "done", "{task} {record}");
    let result: Value = serde_json::from_str(record["turns"][0]["answer"].as_str().unwrap()).unwrap();
    let names = |tools: &Value| {
        let mut names: Vec<_> = tools.as_array().unwrap().iter().map(Value::to_string).collect();
        names.sort();
        names
    };
    assert_eq!(names(&working["tools"]), names(&result["tools"]), "{working}");
    let ended = call(&mut peer, inspect)["capabilities"].clone();
    assert_eq!(ended["tools"], json!([]), "{ended}");
    assert_eq!(ended["skills"], json!([]), "{ended}");
    assert_eq!(
        working["unavailable"],
        json!(["A desktop task gets no skills and only the tools for its own windows."])
    );
    assert_eq!(ended["unavailable"], working["unavailable"]);
    assert_eq!(working["skills"], json!([]));
    let replies = &result["replies"];
    assert_eq!(replies[0]["started"], true, "{replies}");
    assert_eq!(replies[1]["window"]["id"], "0x3", "{replies}");
    assert_eq!(replies[2]["locked"], true);
    assert_eq!(replies[2]["windows"].as_array().unwrap().len(), 1);
    assert_eq!(replies[2]["windows"][0]["thread"], child);
    assert_eq!(replies[2]["windows"][0]["yours"], true);
    assert!(
        replies[3]["text"].is_string() && replies[4]["text"].is_string(),
        "{replies}"
    );
    assert!(
        replies[5]["error"].as_str().is_some_and(|s| s.contains("stepped in")),
        "{replies}"
    );
    assert_eq!(
        fulcrum.state.lock().unwrap().input,
        vec![(child.into(), "0x3".into()); 3]
    );
    lever.kill_and_wait();
    let settings = dir.0.join("settings.json").display().to_string();
    let lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &["--settings".into(), settings], &[]);
    let later = call(&mut handshake(&lever.person), json!({"op":"guidance","thread":child}));
    assert_eq!(later["capabilities"], ended);
}

#[test]
fn stopping_the_group_cancels_a_running_desktop_wait_and_revokes_further_input() {
    let dir = TempDir::new();
    let (fulcrum, lever, mut peer, parent) = start_desktop(
        &dir.0,
        json!([
            {"name":"apps_start","arguments":{"id":"sample.desktop"}},
            {"name":"wait","arguments":{"on":"window_drawn","id":"0x5","timeout_ms":5000}},
            {"name":"key","arguments":{"id":"0x5","key":"Return"}}
        ]),
        false,
    );
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, assignment(&parent));
    let child = receipt["child"].as_str().unwrap();
    let answer = ask_to_start(&mut peer, child);
    fulcrum
        .state
        .lock()
        .unwrap()
        .window_owners
        .insert("0x5".into(), child.into());
    fulcrum.open_window("0x5", "sample", "Mine", 0);
    fulcrum.wait_manager_told();
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
    fulcrum.wait_draw_waits_started(1);
    let stop = json!({"op":"stop-group","thread":parent,"group":receipt["group"]});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    wait_until("the assigned draw wait to be cancelled", || {
        fulcrum.draw_waits_destroyed() == 1
    });
    let task = review_ended(&mut watcher, &receipt);
    assert_eq!(task["state"], "stopped", "{task}");
    assert_eq!(task["group_stopped"], true);
    assert!(fulcrum.state.lock().unwrap().input.is_empty());
}

#[test]
fn moving_the_parent_to_another_harness_ends_a_running_desktop_wait_before_it_can_finish() {
    let dir = TempDir::new();
    let (fulcrum, lever, mut peer, parent) = start_desktop(
        &dir.0,
        json!([
            {"name":"apps_start","arguments":{"id":"sample.desktop"}},
            {"name":"wait","arguments":{"on":"window_drawn","id":"0x5","timeout_ms":5000}},
            {"name":"key","arguments":{"id":"0x5","key":"Return"}}
        ]),
        false,
    );
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, assignment(&parent));
    let child = receipt["child"].as_str().unwrap();
    let answer = ask_to_start(&mut peer, child);
    fulcrum
        .state
        .lock()
        .unwrap()
        .window_owners
        .insert("0x5".into(), child.into());
    fulcrum.open_window("0x5", "sample", "Mine", 0);
    fulcrum.wait_manager_told();
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
    fulcrum.wait_draw_waits_started(1);
    let models = call(&mut peer, json!({"op":"models","instance":"other","cwd":dir.0}));
    let model = &models["models"][0]["id"];
    let moved = call(
        &mut peer,
        json!({"op":"set-model","thread":parent,"instance":"other","model":model}),
    );
    assert_eq!(moved["reply"], "model-set", "{moved}");
    wait_until("the desktop wait to end with the parent's access", || {
        fulcrum.draw_waits_destroyed() == 1
    });
    let task = review_ended(&mut watcher, &receipt);
    let record = resume(&mut peer, child);
    let told = record["turns"][0].to_string();
    assert!(told.contains("lost its workspace or access"), "{task} {record}");
    assert!(!told.contains("timed_out"), "{task} {record}");
    assert!(fulcrum.state.lock().unwrap().input.is_empty());
}

#[test]
fn a_message_that_wakes_an_idle_parent_leaves_the_childs_request_waiting() {
    let dir = TempDir::new();
    let (_fulcrum, lever, mut peer, parent) = start_desktop_with(
        &dir.0,
        json!([
            {"name":"apps_start","arguments":{"id":"sample.desktop"}}
        ]),
        false,
        &["--idle-timeout-ms", "150"],
    );
    let mut watcher = handshake(&lever.person);
    watcher
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, assignment(&parent));
    let child = receipt["child"].as_str().unwrap();
    let answer = ask_to_start(&mut peer, child);
    wait_until("the idle parent to be put away", || {
        lever.log_text().contains(&format!("for {parent} after idle timeout"))
    });
    fs::write(dir.0.join("opened"), "").unwrap();
    fs::write(dir.0.join("hold-check"), "").unwrap();
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"text":"Another question"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    for _ in 0..5 {
        let early = call(&mut peer, answer.clone());
        assert_eq!(early["code"], "refused", "{early}");
        assert!(
            early["message"].as_str().unwrap().contains("Allow this again"),
            "{early}"
        );
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    assert!(!dir.0.join("launched").exists());
    fs::remove_file(dir.0.join("hold-check")).unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 2)), "answered");
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][0]["requests"][0]["state"], "waiting", "{record}");
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
    assert_eq!(review_ended(&mut watcher, &receipt)["state"], "done");
    assert!(dir.0.join("launched").exists());
}

#[test]
fn a_brief_waits_for_its_starting_parent_and_goes_once() {
    for (hold, held) in [("hold-list", "listing-tools"), ("hold-review", "checking-review")] {
        let dir = TempDir::new();
        let (_fulcrum, lever, mut peer, parent) = start_desktop_with(
            &dir.0,
            json!([
                {"name":"apps_start","arguments":{"id":"sample.desktop"}}
            ]),
            false,
            &["--idle-timeout-ms", "150"],
        );
        let mut watcher = handshake(&lever.person);
        watcher
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        resume(&mut watcher, &parent);
        let file = |name: &str| dir.0.join(name);
        fs::write(file(hold), "").unwrap();
        let receipt = call(&mut peer, assignment(&parent));
        let child = receipt["child"].as_str().unwrap();
        wait_until("the child is checked", || file(held).exists());
        wait_until("the idle parent to be put away", || {
            lever.log_text().contains(&format!("for {parent} after idle timeout"))
        });
        fs::write(file("opened"), "").unwrap();
        fs::write(file("hold-check"), "").unwrap();
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":parent,"text":"Another question"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        wait_until("the parent starts", || file("checking-parent").exists());
        fs::remove_file(file(hold)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let record = resume(&mut peer, child);
        assert_eq!(record["turns"][0]["state"], "working", "{record}");
        assert_eq!(
            record["turns"][0]["requests"].as_array().map_or(0, Vec::len),
            0,
            "{record}"
        );
        fs::remove_file(file("hold-check")).unwrap();
        let answer = ask_to_start(&mut peer, child);
        assert_eq!(call(&mut peer, answer)["reply"], "ok");
        assert_eq!(review_ended(&mut watcher, &receipt)["state"], "done");
        let record = resume(&mut peer, child);
        assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    }
}

#[test]
fn stop_or_lost_authority_withdraws_the_launch_without_running_it() {
    for reason in [
        "stop",
        "workspace",
        "policy",
        "promotion",
        "parent",
        "access",
        "socket",
        "replacement",
        "group",
    ] {
        let dir = TempDir::new();
        let (fulcrum, lever, mut peer, parent) = start_desktop(
            &dir.0,
            json!([
                {"name":"apps_start","arguments":{"id":"sample.desktop"}}
            ]),
            false,
        );
        let mut watcher = handshake(&lever.person);
        watcher
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        resume(&mut watcher, &parent);
        let receipt = call(&mut peer, assignment(&parent));
        assert_eq!(receipt["reply"], "desktop-accepted", "{receipt}");
        let child = receipt["child"].as_str().unwrap();
        let answer = ask_to_start(&mut peer, child);
        let _replacement;
        if reason == "workspace" {
            fulcrum.state.lock().unwrap().disconnect_thread = Some(child.into());
        } else if reason == "socket" {
            fs::remove_file(fulcrum.thread_socket_path(child)).unwrap();
        } else if reason == "replacement" {
            let socket = fulcrum.thread_socket_path(child);
            fs::rename(&socket, dir.0.join("retired")).unwrap();
            _replacement = std::os::unix::net::UnixListener::bind(socket).unwrap();
        } else if reason == "group" {
            let group = dir.0.join("groups/threads").join(child).join("cgroup.procs");
            fs::rename(&group, dir.0.join("retired")).unwrap();
            fs::write(group, "").unwrap();
        } else if reason == "access" {
            let tightened = call(&mut peer, json!({"op":"send","thread":parent,"text":"tighten"}));
            assert_eq!(tightened["reply"], "sent", "{tightened}");
            assert_eq!(text_of(&turn_events(&mut peer, &parent, 2)), "after settings");
            assert_eq!(resume(&mut peer, &parent)["mode"], "read-only");
            let mut fresh = assignment(&parent);
            fresh["key"] = json!("after");
            let denied = call(&mut peer, fresh);
            assert_eq!(denied["code"], "refused", "{denied}");
        } else {
            let revoke = match reason {
                "policy" => json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fixture"]}}),
                "promotion" => json!({"op":"promote","thread":child,"task":receipt["task"]}),
                "parent" => json!({"op":"stop","thread":parent}),
                _ => json!({"op":"stop","thread":child}),
            };
            let changed = call(&mut peer, revoke);
            assert_eq!(changed["reply"], "ok", "{reason} {changed}");
        }
        wait_until(&format!("revocation after {reason}"), || {
            resume(&mut peer, child)["turns"][0]["requests"][0]["state"] == "withdrawn"
        });
        let task = review_ended(&mut watcher, &receipt);
        assert_eq!(task["state"], "stopped", "{reason} {task}");
        assert_eq!(call(&mut peer, answer)["reply"], "error");
        let record = resume(&mut peer, child);
        assert_eq!(
            record["turns"][0]["requests"][0]["state"], "withdrawn",
            "{reason} {record}"
        );
        assert!(!dir.0.join("launched").exists());
    }
}

#[test]
fn a_main_session_can_explicitly_assign_one_fresh_desktop_and_only_that() {
    let dir = TempDir::new();
    let (_fulcrum, _lever, mut peer, parent) = start_desktop(&dir.0, json!([]), false);
    let mut request = bridge_assignment("work", "Open the sample app.");
    request["arguments"]["desktop"] = json!({});
    let mut calls = vec![json!({"name":"review_targets","arguments":{"desktop":true}})];
    for invalid in [
        json!(true),
        json!(null),
        json!({"context":"extra"}),
        json!({"reuse_child":"child"}),
    ] {
        let mut bad = request.clone();
        bad["arguments"]["desktop"] = invalid;
        calls.push(bad);
    }
    let mut mixed = request.clone();
    mixed["arguments"]["research"] = json!({});
    calls.push(mixed);
    let mut group = request.clone();
    let assignments = group["arguments"]["assignments"].as_array_mut().unwrap();
    assignments.push(assignments[0].clone());
    calls.push(group);
    let mut stale = request.clone();
    stale["caller"] = json!("other");
    calls.push(stale);
    calls.push(request);
    let n = send_calls(&dir.0, &mut peer, &parent, json!(calls));
    let result = tool_results(&mut peer, &parent, n);
    let replies = result["replies"].as_array().unwrap();
    assert_eq!(replies[0]["targets"][0]["status"], "available", "{replies:?}");
    assert_eq!(replies.len(), calls.len());
    assert!(
        replies[1..replies.len() - 1]
            .iter()
            .all(|item| item["error"].is_string()),
        "{replies:?}"
    );
    let receipt = replies.last().unwrap();
    assert_eq!(receipt["thread"], parent, "{receipt}");
    assert_eq!(receipt["turn"], n);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n + 1)), "answered");
    let record = resume(&mut peer, &parent);
    let tasks = record["turns"][1]["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["kind"], "desktop");
    assert_eq!(tasks[0]["state"], "done", "{tasks:?}");
}

#[test]
fn a_missing_workspace_or_placement_refuses_the_task_before_sending_its_brief() {
    for missing in ["socket", "watcher", "placement", "server"] {
        let dir = TempDir::new();
        let (fulcrum, lever, mut peer, parent) = start_desktop(&dir.0, json!([]), false);
        match missing {
            "socket" => fulcrum.refuse_thread_sockets("Workspace unavailable"),
            "watcher" => fulcrum.set_omit_thread_context(true),
            "placement" => fulcrum.state.lock().unwrap().simulated_cgroups = None,
            _ => fs::write(dir.0.join("active-tool"), "").unwrap(),
        }
        let mut watcher = handshake(&lever.person);
        watcher
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        resume(&mut watcher, &parent);
        let receipt = call(&mut peer, assignment(&parent));
        assert_eq!(receipt["reply"], "desktop-accepted", "{missing} {receipt}");
        let task = review_ended(&mut watcher, &receipt);
        assert_eq!(task["state"], "failed", "{missing} {task}");
        assert!(!dir.0.join("reviews").exists(), "{missing}");
        assert!(!dir.0.join("launched").exists(), "{missing}");
    }
}

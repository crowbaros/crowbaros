use super::*;

mod workspace;
use crate::common::fake_fulcrum::FakeFulcrum;
use crate::common::fake_root_helper::FakeRootHelper;
use crate::common::{wait_until, wait_within};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

const BRIEF: &str = "Open the sample app.";

pub(super) struct Desk {
    pub(super) fulcrum: FakeFulcrum,
    pub(super) lever: RunningLever,
    pub(super) peer: UnixStream,
    pub(super) parent: String,
}

fn open(dir: &Path, fulcrum: &FakeFulcrum, options: &[&str]) -> RunningLever {
    let mut args = vec![
        "--settings".into(),
        dir.join("settings.json").display().to_string(),
        "--cgroup-dir".into(),
        dir.join("groups").display().to_string(),
        "--fulcrum-wayland-socket".into(),
        fulcrum.socket.display().to_string(),
    ];
    args.extend(options.iter().map(|&option| option.to_owned()));
    let (bin, helper) = (dir.join("crowbar"), dir.join("root-helper.sock"));
    RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &args,
        &[
            ("CROWBAR_BIN", bin.to_str().unwrap()),
            ("CROWBAR_ROOT_HELPER_SOCKET", helper.to_str().unwrap()),
        ],
    )
}

pub(super) fn start(dir: &Path, calls: &Value, options: &[&str], others: Vec<Value>) -> Desk {
    let fulcrum = FakeFulcrum::start(dir, vec![]);
    let root = dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    fulcrum.state.lock().unwrap().simulated_cgroups = Some(root.clone());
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
    }] + [{"thing": thing, "act": act, "mutates": True, "needs_root": False,
           "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}
          for thing, act in [("windows", "focus"), ("windows", "move"), ("workspaces", "show")]]}))
elif sys.argv[1] in ("windows", "workspaces"):
    assert sys.argv[3:] == ["--json", "--input", "-"]
    root = Path(__file__).parent
    args = json.load(sys.stdin)
    if (root / "pause-arrangement").exists():
        import time
        (root / "arranging").touch()
        while (root / "pause-arrangement").exists():
            time.sleep(.01)
        owner, source = json.loads((root / "placement").read_text())
        if "expected" in args and (source != 0 or owner != args["expected"]["thread"]):
            sys.exit("The window is no longer on its owner's workspace.")
    with (root / "arranged").open("a") as log:
        print(json.dumps([os.environ["CROWBAR_THREAD_ID"], os.environ["WAYLAND_DISPLAY"],
                          sys.argv[1:3], args]), file=log)
    print(json.dumps({"arranged": True}))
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
    fs::write(dir.join("window-calls"), calls.to_string()).unwrap();
    let mut instances = vec![codex_instance("fixture", "Fixture", dir)];
    instances.extend(others);
    fs::write(
        dir.join("settings.json"),
        json!({"version":1,"instances":instances,"new_thread":{}}).to_string(),
    )
    .unwrap();
    let lever = open(dir, &fulcrum, options);
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    crate::claude_code::wait_for_instance_state(&mut peer, "fixture", "signed-in");
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir,"instance":"fixture","text":"Private parent question"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 1)), "answered");
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":dir}));
    Desk {
        fulcrum,
        lever,
        peer,
        parent,
    }
}

pub(super) fn assignment(parent: &str) -> Value {
    let mut request = limited_task(parent, "windows", BRIEF);
    request["assignments"][0]["access"] = json!("parent");
    request
}

impl Desk {
    fn watch(&self) -> UnixStream {
        let mut watcher = handshake(&self.lever.person);
        watcher.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        resume(&mut watcher, &self.parent);
        watcher
    }

    fn give(&mut self) -> (Value, String) {
        let receipt = call(&mut self.peer, assignment(&self.parent));
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
        (receipt, child)
    }

    fn owns(&self, window: &str, thread: &str) {
        let mut state = self.fulcrum.state.lock().unwrap();
        state.window_owners.insert(window.into(), thread.into());
    }

    fn asked(&mut self, child: &str, kind: &str, state: &str) -> Value {
        let mut request = Value::Null;
        wait_until(&format!("the child's {kind} to be {state}"), || {
            let record = resume(&mut self.peer, child);
            request = record["turns"][0][kind]
                .as_array()
                .and_then(|all| all.iter().find(|one| one["state"] == state).cloned())
                .unwrap_or_default();
            !request.is_null()
        });
        request
    }
}

fn replies(record: &Value) -> Value {
    serde_json::from_str::<Value>(record["turns"][0]["answer"].as_str().unwrap()).unwrap()
}

#[test]
fn arranging_a_childs_window_runs_on_the_parents_socket_and_never_gives_a_share() {
    let dir = TempDir::new();
    let mut desk = start(&dir.0, &json!([]), &[], Vec::new());
    let mut watcher = desk.watch();
    let (receipt, child) = desk.give();
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done");
    let parent = &desk.parent;
    assert_eq!(text_of(&turn_events(&mut watcher, parent, 2)), "answered");
    desk.fulcrum.state.lock().unwrap().shares = Some(HashSet::new());
    desk.owns("0x1", parent);
    desk.owns("0x2", &child);
    desk.fulcrum.open_window("0x1", "sample", "Chapter", 0);
    desk.fulcrum.open_window("0x2", "sample", "Chapter", 0);
    desk.fulcrum.wait_manager_told();
    let task = &receipt["tasks"][0]["task"];
    let arrange = |task: &Value, window: &str| {
        json!({
            "name":"task_workspace","arguments":{"task":task,"action":"bring_here","window":window,"workspace":1}
        })
    };
    let selected = arrange(task, "0x2");
    let mut helper = selected.clone();
    helper["caller"] = json!("worker");
    fs::write(dir.0.join("bridge-apart"), "").unwrap();
    let turn = send_calls(
        &dir.0,
        &mut desk.peer,
        parent,
        json!([
            helper,
            arrange(task, "0x1"),
            arrange(task, "0x3"),
            arrange(&json!("other"), "0x2"),
            selected
        ]),
    );
    wait_until("the bridge to start", || dir.0.join("bridge-up").exists());
    real_client::place_in_group(&thread_groups(&dir.0), parent);
    fs::write(dir.0.join("placed"), "").unwrap();
    let result = tool_results(&mut desk.peer, parent, turn);
    assert!(result["tools"].as_array().unwrap().contains(&json!("task_workspace")));
    let replies = &result["replies"];
    for i in 0..4 {
        assert!(replies[i]["error"].is_string(), "{replies}");
    }
    assert_eq!(replies[4]["arranged"], true, "{replies}");
    let socket = desk.fulcrum.thread_socket_path(parent);
    let actions: Vec<Value> = fs::read_to_string(dir.0.join("arranged"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            json!([parent, socket, ["windows","move"], {"window":"0x2","workspace":1}]),
            json!([parent, socket, ["workspaces","show"], {"workspace":1}])
        ]
    );
    {
        let state = desk.fulcrum.state.lock().unwrap();
        assert_eq!(state.window_owners["0x2"], child);
        assert!(state.input.is_empty());
        assert_eq!(state.shares, Some(HashSet::new()));
    }
    fs::remove_file(dir.0.join("placed")).unwrap();
    fs::remove_file(dir.0.join("bridge-up")).unwrap();
    let turn = send_calls(&dir.0, &mut desk.peer, parent, json!([selected]));
    wait_until("the second bridge to start", || dir.0.join("bridge-up").exists());
    real_client::place_in_group(&thread_groups(&dir.0), parent);
    drop(desk.fulcrum);
    fs::write(dir.0.join("placed"), "").unwrap();
    let result = tool_results(&mut desk.peer, parent, turn);
    assert!(result["replies"][0]["error"].is_string(), "{result}");
    assert_eq!(fs::read_to_string(dir.0.join("arranged")).unwrap().lines().count(), 2);
}

#[test]
fn a_child_cannot_use_what_is_the_parents_and_asks_the_person_for_its_own() {
    let dir = TempDir::new();
    let root = FakeRootHelper::always_yes(&dir.0.join("root-helper.sock"));
    let calls = json!([
        {"name":"desktop_context","caller":"foreign","arguments":{}},
        {"name":"key","arguments":{"id":"0x1","key":"Return"}},
        {"name":"key","arguments":{"id":"0x2","key":"Return"}},
        {"name":"read_clipboard","arguments":{}},
        {"name":"run_as_root","arguments":{"argv":["true"],"cwd":"/"}},
        {"name":"delegate","arguments":{}},
        {"name":"task_message","arguments":{"key":"a","to":"parent","text":"Hello"}}
    ]);
    let mut desk = start(&dir.0, &calls, &[], Vec::new());
    let parent = desk.parent.clone();
    desk.owns("0x1", &parent);
    desk.fulcrum.state.lock().unwrap().shares = Some(
        [
            (parent.clone(), "0x2".to_owned()),
            (parent.clone(), "clipboard".to_owned()),
        ]
        .into(),
    );
    desk.fulcrum.open_window("0x1", "sample", "Parent window", 0);
    desk.fulcrum.open_window("0x2", "sample", "Person window", 1);
    let mut surface = handshake(&desk.lever.surface);
    call(&mut surface, json!({"op":"instances"}));
    let mut watcher = desk.watch();
    let (receipt, child) = desk.give();
    for (target, answer) in [("0x1", "no"), ("0x2", "once"), ("clipboard", "no")] {
        let card = desk.asked(&child, "share_requests", "waiting");
        if target == "clipboard" {
            assert_eq!(card["kind"], "clipboard", "{card}");
        } else {
            assert_eq!(card["kind"], "use_window", "{card}");
            assert_eq!(card["target"], target, "{card}");
        }
        if answer == "once" {
            let own = (child.clone(), target.to_owned());
            desk.fulcrum.state.lock().unwrap().shares.as_mut().unwrap().insert(own);
        }
        let request = json!({"op":"answer-share","thread":child,"request":card["request"],"answer":answer});
        assert_eq!(call(&mut surface, request)["reply"], "ok");
    }
    let task = task_ended(&mut watcher, &receipt);
    let record = resume(&mut desk.peer, &child);
    assert_eq!(task["state"], "done", "{task} {record}");
    let result = replies(&record);
    let heard = result["replies"].as_array().unwrap();
    assert_eq!(heard.len(), 7, "{heard:?}");
    for refused in [0, 1, 3, 5, 6] {
        assert!(heard[refused]["error"].is_string(), "{refused} {heard:?}");
    }
    assert!(heard[2]["text"].is_string(), "{heard:?}");
    assert_eq!(
        desk.fulcrum.state.lock().unwrap().input,
        [(child.clone(), "0x2".to_owned())]
    );
    let acts = root.requests();
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert_eq!(acts[0]["thread_id"], child.as_str(), "{acts:?}");
    assert_eq!(
        heard[6]["error"], "This assignment works independently. Put what you found in your answer.",
        "{heard:?}"
    );
    let tools = result["tools"].as_array().unwrap();
    for (tool, offered) in [
        ("delegate", true),
        ("launch_thread", false),
        ("task_message", true),
        ("task_messages", true),
    ] {
        assert_eq!(tools.contains(&json!(tool)), offered, "{tool}: {result}");
    }
    let parent = resume(&mut desk.peer, &parent)["turns"][0].clone();
    assert!(
        parent["share_requests"].as_array().is_none_or(Vec::is_empty),
        "{parent}"
    );
    assert!(!record.to_string().contains("Private parent question"));
}

#[test]
fn a_childs_app_pointer_and_keyboard_stay_on_its_own_socket_and_yield_to_the_person() {
    let dir = TempDir::new();
    let calls = json!([
        {"name":"apps_start","arguments":{"id":"sample.desktop"}},
        {"name":"wait","arguments":{"on":"window_opened","timeout_ms":5000}},
        {"name":"click","arguments":{"id":"0x3","x":20,"y":10}},
        {"name":"type","arguments":{"id":"opened-window","text":"sample"}},
        {"name":"key","arguments":{"id":"opened-window","key":"Return"}}
    ]);
    let mut desk = start(&dir.0, &calls, &[], Vec::new());
    let parent = desk.parent.clone();
    {
        let mut state = desk.fulcrum.state.lock().unwrap();
        state.locked = true;
        state.shares = Some(HashSet::new());
        state.step_in_after = Some(2);
    }
    desk.owns("0x2", &parent);
    desk.fulcrum.open_window("0x1", "sample", "Unrelated", 1);
    desk.fulcrum.open_window("0x2", "sample", "Parent", 0);
    let mut watcher = desk.watch();
    let (receipt, child) = desk.give();
    wait_until("the app to start in the child's group", || {
        dir.0.join("launched").exists()
    });
    let mut launched = Value::Null;
    wait_until("the app to say where it runs", || {
        launched = serde_json::from_str(&fs::read_to_string(dir.0.join("launched")).unwrap()).unwrap_or_default();
        launched.is_array()
    });
    assert_eq!(launched, json!([child, desk.fulcrum.thread_socket_path(&child)]));
    assert_ne!(launched[1], json!(desk.fulcrum.thread_socket_path(&parent)));
    desk.owns("0x3", &child);
    desk.fulcrum.wait_thread_told(&child);
    desk.fulcrum.open_window("0x3", "sample", "Mine", 0);
    let task = task_ended(&mut watcher, &receipt);
    let record = resume(&mut desk.peer, &child);
    assert_eq!(task["state"], "done", "{task} {record}");
    let heard = replies(&record)["replies"].clone();
    assert_eq!(heard[0]["started"], true, "{heard}");
    assert_eq!(heard[1]["window"]["id"], "0x3", "{heard}");
    assert!(heard[2]["text"].is_string() && heard[3]["text"].is_string(), "{heard}");
    assert!(
        heard[4]["error"]
            .as_str()
            .is_some_and(|text| text.contains("stepped in")),
        "{heard}"
    );
    assert_eq!(desk.fulcrum.state.lock().unwrap().input, vec![(child, "0x3".into()); 3]);
}

#[test]
fn stopping_a_child_or_lowering_its_parent_ends_its_wait_before_it_can_act() {
    for how in ["stop-group", "stop-child", "stop-parent", "lower"] {
        let dir = TempDir::new();
        let calls = json!([
            {"name":"wait","arguments":{"on":"window_opened","timeout_ms":5000}},
            {"name":"wait","arguments":{"on":"window_drawn","id":"opened-window","timeout_ms":5000}},
            {"name":"key","arguments":{"id":"opened-window","key":"Return"}}
        ]);
        let mut desk = start(&dir.0, &calls, &[], Vec::new());
        let parent = desk.parent.clone();
        let mut watcher = desk.watch();
        let (receipt, child) = desk.give();
        desk.owns("0x5", &child);
        desk.fulcrum.wait_thread_told(&child);
        desk.fulcrum.open_window("0x5", "sample", "Mine", 0);
        desk.fulcrum.wait_draw_waits_started(1);
        let (request, reply) = match how {
            "stop-group" => (
                json!({"op":"stop-group","thread":parent,"group":receipt["group"]}),
                "ok",
            ),
            "stop-child" => (json!({"op":"stop","thread":child}), "ok"),
            "stop-parent" => (json!({"op":"stop","thread":parent}), "ok"),
            _ => (json!({"op":"send","thread":parent,"text":"tighten"}), "sent"),
        };
        let changed = call(&mut desk.peer, request);
        assert_eq!(changed["reply"], reply, "{how} {changed}");
        wait_until(&format!("the wait to end after {how}"), || {
            desk.fulcrum.draw_waits_destroyed() == 1
        });
        let task = task_ended(&mut watcher, &receipt);
        assert_eq!(task["state"], "stopped", "{how} {task}");
        assert!(desk.fulcrum.state.lock().unwrap().input.is_empty(), "{how}");
    }
}

#[test]
fn stopping_a_child_or_lowering_its_parent_withdraws_the_app_it_asked_to_open() {
    for how in ["stop-child", "stop-parent", "lower"] {
        let dir = TempDir::new();
        fs::write(dir.0.join("never-asks"), "").unwrap();
        let calls = json!([{"name":"apps_start","arguments":{"id":"sample.desktop"}}]);
        let mut desk = start(&dir.0, &calls, &[], Vec::new());
        let parent = desk.parent.clone();
        let mut watcher = desk.watch();
        let (receipt, child) = desk.give();
        let card = desk.asked(&child, "requests", "waiting");
        let (request, reply) = match how {
            "stop-child" => (json!({"op":"stop","thread":child}), "ok"),
            "stop-parent" => (json!({"op":"stop","thread":parent}), "ok"),
            _ => (json!({"op":"send","thread":parent,"text":"tighten"}), "sent"),
        };
        let changed = call(&mut desk.peer, request);
        assert_eq!(changed["reply"], reply, "{how} {changed}");
        desk.asked(&child, "requests", "withdrawn");
        assert_eq!(task_ended(&mut watcher, &receipt)["state"], "stopped", "{how}");
        let late = json!({"op":"answer","thread":child,"request":card["request"],"answer":"once"});
        assert_eq!(call(&mut desk.peer, late)["reply"], "error", "{how}");
        assert!(!dir.0.join("launched").exists(), "{how}");
    }
}

#[test]
fn a_childs_request_leaves_its_idle_parent_asleep_and_waits_while_a_message_wakes_it() {
    let dir = TempDir::new();
    fs::write(dir.0.join("never-asks"), "").unwrap();
    fs::write(dir.0.join("record-pids"), "").unwrap();
    let calls = json!([{"name":"apps_start","arguments":{"id":"sample.desktop"}}]);
    let mut desk = start(&dir.0, &calls, &["--idle-timeout-ms", "150"], Vec::new());
    let parent = desk.parent.clone();
    let mut watcher = desk.watch();
    let (receipt, child) = desk.give();
    let card = desk.asked(&child, "requests", "waiting");
    assert!(card.to_string().contains("sample.desktop"), "{card}");
    let pids = dir.0.join(format!("pids-{parent}"));
    let parent_runs = || {
        fs::read_to_string(&pids)
            .unwrap()
            .lines()
            .last()
            .is_some_and(|pid| Path::new("/proc").join(pid).join("cmdline").exists())
    };
    wait_within(Duration::from_secs(10), "the parent to go idle", || !parent_runs());
    let starts = fs::read_to_string(&pids).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(fs::read_to_string(&pids).unwrap(), starts);
    fs::write(dir.0.join("hold-check"), "").unwrap();
    let sent = call(
        &mut desk.peer,
        json!({"op":"send","thread":parent,"text":"Another question"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    wait_until("the parent to start again", || dir.0.join("checking-parent").exists());
    assert_eq!(desk.asked(&child, "requests", "waiting"), card);
    fs::remove_file(dir.0.join("hold-check")).unwrap();
    assert_eq!(text_of(&turn_events(&mut desk.peer, &parent, 2)), "answered");
    assert_eq!(desk.asked(&child, "requests", "waiting"), card);
    assert!(!dir.0.join("launched").exists());
    let answer = json!({"op":"answer","thread":child,"request":card["request"],"answer":"once"});
    assert_eq!(call(&mut desk.peer, answer)["reply"], "ok");
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done");
    assert!(dir.0.join("launched").exists());
}

#[test]
fn a_child_that_only_reads_has_no_windows_and_only_the_task_tools_before_and_after_a_restart() {
    for interrupted in [false, true] {
        let dir = TempDir::new();
        let mut desk = start(&dir.0, &json!([]), &[], Vec::new());
        let parent = desk.parent.clone();
        let mut watcher = desk.watch();
        if interrupted {
            fs::write(dir.0.join("hold-review"), "").unwrap();
        }
        let receipt = call(&mut desk.peer, limited_task(&parent, "saved", "Private review"));
        let child = receipt["tasks"][0]["child"].as_str().unwrap();
        if interrupted {
            wait_until("the session to be checked", || dir.0.join("checking-review").exists());
        } else {
            assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done");
            assert_eq!(text_of(&turn_events(&mut watcher, &parent, 2)), "answered");
        }
        desk.lever.kill_and_wait();
        let _ = fs::remove_file(dir.0.join("hold-review"));
        desk.lever = open(&dir.0, &desk.fulcrum, &[]);
        desk.peer = handshake(&desk.lever.person);
        desk.peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        crate::claude_code::wait_for_instance_state(&mut desk.peer, "fixture", "signed-in");
        call(&mut desk.peer, json!({"op":"models","instance":"fixture","cwd":dir.0}));
        if interrupted {
            let held = call(&mut desk.peer, json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
            assert_eq!(
                (&held["access"], &held["state"]),
                (&json!("commands"), &json!("interrupted")),
                "{held}"
            );
            let resumed = json!({"op":"recover-tasks","thread":parent,"group":held["group"],
                "revision":held["recovery"]["revision"],"action":{"kind":"resume","task":held["id"]}});
            assert_eq!(call(&mut desk.peer, resumed)["reply"], "ok");
        } else {
            let sent = call(
                &mut desk.peer,
                json!({"op":"send","thread":child,"text":"What did you see?"}),
            );
            assert_eq!(sent["reply"], "sent", "{sent}");
        }
        let expected = if interrupted { "Independent answer" } else { "answered" };
        let mut record = Value::Null;
        wait_until("the child to answer", || {
            record = resume(&mut desk.peer, child);
            let turn = record["turns"].as_array().unwrap().last().unwrap();
            turn["state"] == "done" && turn["answer"] == expected
        });
        assert_eq!(record["mode"], "read-only+never", "{record}");
        assert_eq!(record["parent"]["access"], "commands", "{record}");
        assert_eq!(fs::read_to_string(dir.0.join("access")).unwrap(), "readOnly/never");
        let sockets = &desk.fulcrum.state.lock().unwrap().thread_socket_paths;
        assert!(
            sockets.contains_key(&parent) && !sockets.contains_key(child),
            "{sockets:?}"
        );
        let able = call(&mut desk.peer, json!({"op":"guidance","thread":child}))["capabilities"].clone();
        let mut tools: Vec<_> = able["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool.as_str().unwrap())
            .collect();
        tools.sort_unstable();
        assert_eq!(tools, nested::TASK_TOOLS, "{able}");
        assert_eq!(able["skills"], json!([]), "{able}");
        if interrupted {
            wait_until("the result to return", || {
                let turns = resume(&mut desk.peer, &parent)["turns"].clone();
                turns.as_array().unwrap().last().unwrap()["message"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("Results for turn 1."))
            });
        }
    }
}

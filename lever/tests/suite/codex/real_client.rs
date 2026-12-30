//! Lever and its bridge against the real Codex CLI, with a scripted Model on
//! loopback. The other Codex tests use a scripted app server, which can agree
//! with Lever about something Codex does differently.

use super::windows::{self, Desk};
use super::*;
use crate::common::{ask_lever, wait_within};
use rustix::net::{self, AddressFamily, SocketType};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::fd::OwnedFd;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// A cold start of the real client on a small machine.
pub(super) const PATIENCE: Duration = Duration::from_secs(30);
pub(super) const PLAIN_CALLS: &str = "gpt-5.5";
pub(super) const CODE_MODE: &str = "gpt-6.2-astra";

pub(super) struct Model {
    server: Child,
    port: String,
}

impl Model {
    fn lose(self) -> OwnedFd {
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port.parse().unwrap());
        drop(self);
        let closed = net::socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
        net::sockopt::set_socket_reuseaddr(&closed, true).unwrap();
        net::bind(&closed, &address).unwrap();
        closed
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn start_model(args: &[&str]) -> (Model, String) {
    start_script("responses_stub.py", args)
}

pub(super) fn start_script(name: &str, args: &[&str]) -> (Model, String) {
    let stub = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/suite/codex")
        .join(name);
    let server = Command::new("/usr/bin/python3")
        .arg(stub)
        .args(args)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut model = Model {
        server,
        port: String::new(),
    };
    let mut line = String::new();
    BufReader::new(model.server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    line.trim().clone_into(&mut model.port);
    let port = model.port.clone();
    (model, port)
}

/// An instance named `real` whose Model makes `calls`. It has a home of
/// its own and no account. Its proxy points at a closed port, which keeps
/// what Codex fetches over HTTP on this machine.
pub(super) fn real_codex(dir: &Path, model: &str, calls: &Value) -> (Model, Value) {
    let program = std::env::var("CROWBAR_CODEX").expect("set CROWBAR_CODEX to the program");
    let style = if model == CODE_MODE { "code-mode" } else { "plain" };
    let (server, port) = start_model(&[style, &calls.to_string()]);
    let home = dir.join("real");
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join("config.toml"),
        format!(
            r#"model = "{model}"
model_provider = "scripted"
check_for_update_on_startup = false

[analytics]
enabled = false

[model_providers.scripted]
name = "Scripted"
base_url = "http://127.0.0.1:{port}/v1"
wire_api = "responses"
requires_openai_auth = false
"#
        ),
    )
    .unwrap();
    let instance = json!({"id":"real","kind":"codex","name":"Real","enabled":true,
        "program":program,"config_dir":home,"env":only_loopback(json!({}))});
    (server, instance)
}

pub(super) fn only_loopback(mut env: Value) -> Value {
    let closed = "http://127.0.0.1:9";
    for (name, address) in [
        ("HTTP_PROXY", closed),
        ("HTTPS_PROXY", closed),
        ("ALL_PROXY", closed),
        ("NO_PROXY", "127.0.0.1"),
    ] {
        env[name] = json!(address);
        env[name.to_lowercase()] = json!(address);
    }
    env
}

fn ready(peer: &mut UnixStream, cwd: &Path) {
    ready_when(peer, cwd, "signed-in");
}

pub(super) fn ready_when(peer: &mut UnixStream, cwd: &Path, state: &str) {
    instance_ready(peer, cwd, "real", state);
}

#[test]
fn readiness_rechecks_the_selected_harness_after_a_missed_first_account_reply() {
    let dir = TempDir::new();
    let marker = dir.0.join("fail-account");
    fs::write(&marker, "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let initial = call(&mut peer, json!({"op":"instances"}));
    assert_ne!(instance_state(&initial, "fixture"), "signed-in");
    fs::remove_file(marker).unwrap();
    let models = instance_ready(&mut peer, &dir.0, "fixture", "signed-in");
    assert_eq!(models["models"][0]["id"], "fixture");
}

fn instance_state<'a>(snapshot: &'a Value, id: &str) -> &'a str {
    assert_eq!(snapshot["reply"], "instances");
    snapshot["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|instance| instance["id"] == id)
        .expect("the configured harness")["state"]
        .as_str()
        .expect("a harness state")
}

pub(super) fn instance_ready(peer: &mut UnixStream, cwd: &Path, id: &str, state: &str) -> Value {
    peer.set_read_timeout(Some(PATIENCE)).unwrap();
    let started = std::time::Instant::now();
    let snapshot = call(peer, json!({"op":"instances"}));
    let first = instance_state(&snapshot, id);
    if first != state {
        let remaining = PATIENCE
            .checked_sub(started.elapsed())
            .expect("time to recheck the harness");
        peer.set_read_timeout(Some(remaining)).unwrap();
        let checked = call(peer, json!({"op":"check-instances","id":id}));
        peer.set_read_timeout(Some(PATIENCE)).unwrap();
        assert_eq!(instance_state(&checked, id), state, "{id} first reported {first}");
    }
    let models = call(peer, json!({"op":"models","instance":id,"cwd":cwd}));
    assert_eq!(models["reply"], "models", "{models}");
    models
}

pub(super) fn schedule_results(folder: &Path) -> Vec<String> {
    let path = folder.join("schedule-results.json");
    let mut response = None;
    wait_within(PATIENCE, "the helper to check its scheduling tools", || {
        response = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        response.is_some()
    });
    response.unwrap()
}

pub(super) fn heard(peer: &mut UnixStream, child: &str) -> Vec<Value> {
    let record = resume(peer, child);
    let answer = record["turns"][0]["answer"].as_str().unwrap();
    serde_json::from_str::<Vec<String>>(answer)
        .unwrap_or_else(|_| panic!("{record}"))
        .into_iter()
        .map(|text| serde_json::from_str(&text).unwrap_or(Value::String(text)))
        .collect()
}

fn a_child_uses_its_own_window(model: &str) {
    let dir = TempDir::new();
    let calls = json!([
        {"name":"apps_start","arguments":{"id":"sample.desktop"}},
        {"name":"wait","arguments":{"on":"window_opened","timeout_ms":60000}},
        {"name":"read_clipboard","arguments":{}},
        {"name":"key","arguments":{"id":"0x3","key":"Return"}}
    ]);
    let (_model, instance) = real_codex(&dir.0, model, &calls);
    let Desk {
        fulcrum,
        lever,
        mut peer,
        parent,
    } = windows::start(&dir.0, &json!([]), &[], vec![instance]);
    fulcrum.state.lock().unwrap().shares = Some(Default::default());
    ready(&mut peer, &dir.0);
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, &parent);
    let mut task = windows::assignment(&parent);
    task["assignments"][0]["instance"] = json!("real");
    task["assignments"][0]["model"] = json!(model);
    let receipt = call(&mut peer, task);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_within(PATIENCE, "the app to launch for the child", || {
        dir.0.join("launched").exists()
    });
    fulcrum
        .state
        .lock()
        .unwrap()
        .window_owners
        .insert("0x3".into(), child.into());
    fulcrum.wait_thread_told(child);
    fulcrum.open_window("0x3", "sample", "Mine", 0);
    let ended = task_ended(&mut watcher, &receipt);
    let record = resume(&mut peer, child);
    assert_eq!(ended["state"], "done", "{ended} {record}");
    let heard = heard(&mut peer, child);
    assert_eq!(heard[0]["started"], true, "{heard:?}");
    assert_eq!(heard[1]["window"]["id"], "0x3", "{heard:?}");
    assert!(heard[2].as_str().unwrap().contains("not shared"), "{heard:?}");
    assert_eq!(
        fulcrum.state.lock().unwrap().input,
        [(child.to_owned(), "0x3".to_owned())],
        "{heard:?}"
    );
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_as_a_child_opens_an_app_and_uses_its_own_window() {
    a_child_uses_its_own_window(PLAIN_CALLS);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_as_a_child_uses_its_own_window_through_code_mode() {
    a_child_uses_its_own_window(CODE_MODE);
}

fn an_opened_image_is_named(model: &str) {
    let dir = TempDir::new();
    let file = dir.0.join("shot.png");
    image::RgbImage::new(64, 48).save(&file).unwrap();
    let calls = json!([{"name":"view_image","native":true,"arguments":{"path":file}}]);
    let (_model, instance) = real_codex(&dir.0, model, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"text":"Look at the picture"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let record = resume(&mut peer, thread);
    let act = &record["turns"][0]["acts"][0];
    for (field, wanted) in [
        ("kind", json!("read")),
        ("title", json!("View image")),
        ("state", json!("done")),
        ("detail", json!(file)),
    ] {
        assert_eq!(act[field], wanted, "{field}: {record}");
    }
    crate::common::assert_pictures(&lever, thread, &[(Some("shot.png"), 64, 48)]);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_names_the_image_it_opened() {
    an_opened_image_is_named(PLAIN_CALLS);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_names_the_image_it_opened_through_code_mode() {
    an_opened_image_is_named(CODE_MODE);
}

/// Gives `brief` to the instance named `real` in a group that exchanges
/// messages, and answers with what the delegate heard once the parent has its
/// message.
pub(super) fn shares_a_message(
    lever: &RunningLever,
    peer: &mut UnixStream,
    dir: &Path,
    parent: &str,
    assignment: &Value,
) -> Vec<Value> {
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, parent);
    let request = json!({"name":"delegate","arguments":{"key":"short","messages":true,"assignments":[assignment]}});
    let turn = send_calls(dir, peer, parent, json!([request]));
    let receipt = tool_results(peer, parent, turn)["replies"][0]["tasks"][0].clone();
    let child = receipt["child"].as_str().unwrap_or_else(|| panic!("{receipt}"));
    assert_eq!(receipt["access"], assignment["access"], "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    assert_eq!(ended["state"], "done", "{ended} {}", resume(peer, child));
    let tasks = call(peer, json!({"op":"tasks","thread":parent}));
    let message = &tasks["tasks"][0]["discussion"]["messages"][0];
    assert_eq!(message["text"], "The section is short.", "{tasks}");
    assert_eq!(message["sender"]["thread"], child, "{tasks}");
    assert_eq!(message["to"], json!(parent), "{tasks}");
    heard(peer, child)
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_shares_a_message_with_the_parent_whatever_its_access() {
    for access in ["parent", "commands"] {
        let dir = TempDir::new();
        let calls = json!([
            {"name":"task_messages","arguments":{}},
            {"name":"task_message","arguments":{"key":"short","to":"parent","text":"The section is short."}},
            {"name":"task_messages","arguments":{}}
        ]);
        let (_model, instance) = real_codex(&dir.0, CODE_MODE, &calls);
        let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &dir.0);
        ready(&mut peer, &dir.0);
        let assignment =
            json!({"instance":"real","model":CODE_MODE,"effort":"high","brief":"Read the draft.","access":access});
        let heard = shares_a_message(&lever, &mut peer, &dir.0, &parent, &assignment);
        assert_eq!(heard[0]["messages"], json!([]), "{heard:?}");
        assert_eq!(heard[2]["messages"], json!([heard[1]]), "{heard:?}");
    }
}

pub(super) fn processes_of(thread: &str) -> Vec<u32> {
    let owner = format!("CROWBAR_THREAD_ID={thread}");
    let mut found: Vec<u32> = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|pid| {
            fs::read(format!("/proc/{pid}/environ"))
                .is_ok_and(|env| env.split(|byte| *byte == 0).any(|line| line == owner.as_bytes()))
        })
        .collect();
    let mut all = Vec::new();
    while let Some(pid) = found.pop() {
        for task in fs::read_dir(format!("/proc/{pid}/task"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let children = fs::read_to_string(task.path().join("children")).unwrap_or_default();
            found.extend(children.split_whitespace().map(|child| child.parse::<u32>().unwrap()));
        }
        all.push(pid);
    }
    all
}

pub(super) fn place_in_group(groups: &Path, thread: &str) {
    let is_bridge = |pid: &u32| {
        fs::read(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|command| command.split(|byte| *byte == 0).any(|part| part == b"mcp-bridge"))
    };
    let mut processes = Vec::new();
    wait_within(PATIENCE, "the bridge to start", || {
        processes = processes_of(thread);
        processes.iter().any(is_bridge)
    });
    let group: Vec<_> = processes.iter().map(ToString::to_string).collect();
    fs::write(
        groups.join("threads").join(thread).join("cgroup.procs"),
        group.join("\n"),
    )
    .unwrap();
}

fn a_side_does_what_the_person_asks(model: &str, mode: &str) {
    let dir = TempDir::new();
    let calls = json!([
        {"name":"exec_command","native":true,"side":true,"arguments":{
            "cmd":"echo done > made-in-side; until [ -e placed ]; do sleep 0.05; done"}},
        {"name":"read_thread","side":true,"arguments":{}},
        {"name":"send_thread","side":true,"arguments":{"message":"Wait for the dates."}},
        {"name":"send_thread","side":true,"arguments":{"message":"Wait for the dates."}}
    ]);
    let (_model, instance) = real_codex(&dir.0, model, &calls);
    let fulcrum = manager_with_groups(&dir.0);
    let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![instance]);
    let mut person = handshake(&lever.person);
    person.set_read_timeout(Some(PATIENCE)).unwrap();
    ready(&mut person, &dir.0);
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"mode":mode,"text":"Write the plan"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut person, parent, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let saved = resume(&mut person, parent);
    assert_eq!(saved["mode"], mode, "{saved}");
    let mut drawer = handshake(&lever.surface);
    drawer.set_read_timeout(Some(PATIENCE)).unwrap();
    let side = call(
        &mut drawer,
        json!({"op":"ask-side","draft_key":format!("{:032x}", 1),"text":"Tell the parent to wait for the dates","source":{
            "thread":parent,"instance":"real","cwd":dir.0,"project":null,
            "model":model,"effort":saved["effort"].as_str().unwrap_or_default()}}),
    );
    assert_eq!(side["reply"], "sent", "{side}");
    let side = side["thread"].as_str().unwrap();
    wait_within(PATIENCE, "the command to run", || dir.0.join("made-in-side").exists());
    place_in_group(&thread_groups(&dir.0), side);
    fs::write(dir.0.join("placed"), "").unwrap();
    let mut answered = Vec::new();
    wait_within(PATIENCE, "the Side turn to end", || {
        let record = resume(&mut drawer, side);
        for request in record["turns"][0]["requests"].as_array().into_iter().flatten() {
            if request["state"] == "waiting" && !answered.contains(&request["request"]) {
                assert_ne!(mode, "unrestricted", "{request}");
                let reply = call(
                    &mut drawer,
                    json!({"op":"answer","thread":side,"request":request["request"],"answer":"once"}),
                );
                assert_eq!(reply["reply"], "ok", "{request} {reply}");
                answered.push(request["request"].clone());
            }
        }
        record["turns"][0]["ended"].is_number()
    });
    let record = resume(&mut drawer, side);
    assert_eq!(record["turns"][0]["state"], "done", "{record}");
    assert_eq!(record["mode"], mode);
    assert_eq!(record["side"]["context"], "native", "{record}");
    let heard = heard(&mut drawer, side);
    assert_eq!(fs::read_to_string(dir.0.join("made-in-side")).unwrap(), "done\n");
    assert_eq!(heard[1]["turns"][0]["message"], "Write the plan", "{heard:?}");
    assert_eq!(heard[2]["delivered"], "started", "{heard:?}");
    assert_eq!(heard[3]["delivered"], "already", "{heard:?}");
    assert_eq!(answered.is_empty(), mode == "unrestricted");
    wait_within(PATIENCE, "the parent to answer", || {
        resume(&mut drawer, parent)["turns"][1]["state"] == "done"
    });
    let turns = resume(&mut drawer, parent)["turns"].clone();
    assert_eq!(turns.as_array().unwrap().len(), 2, "{turns}");
    assert_eq!(
        turns[1]["message"],
        format!("Message from [Side](crowbar-thread://{side}), opened alongside this thread:\n\nWait for the dates.")
    );
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_works_in_side_and_tells_its_parent_once() {
    a_side_does_what_the_person_asks(CODE_MODE, "unrestricted");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_side_asks_before_it_tells_its_parent_when_the_parent_would_ask() {
    a_side_does_what_the_person_asks(CODE_MODE, "workspace-write");
}

fn gives_work_that_comes_back(
    lever: &RunningLever,
    person: &mut UnixStream,
    cwd: &Path,
    model: &str,
    mode: &str,
    brief: &str,
) -> (String, String) {
    let sent = call(
        person,
        json!({"op":"send","cwd":cwd,"instance":"real","model":model,"mode":mode,"text":"Plan the change"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(person, &parent, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, &parent);
    let receipt = call(
        person,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"first","assignments":[
            {"instance":"real","model":model,"effort":"high","brief":brief,"access":"parent"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    assert_eq!((&ended["state"], &ended["child"]["turn"]), (&json!("done"), &json!(2)));
    let child = ended["child"]["thread"].as_str().unwrap().to_owned();
    (parent, child)
}

pub(super) fn parts_in_order(model: &str, brief: &str) -> Value {
    let part = |name: &str, after: &[u32]| {
        json!({"instance":"real","model":model,"effort":"high","brief":brief,"purpose":name,"access":"parent",
            "after":after})
    };
    json!({"key":"order","report":"group","assignments":[
        part("Check the API", &[]), part("Check the tests", &[]), part("Write the summary", &[1, 2])]})
}

pub(super) fn an_order_under_a_delegate(
    lever: &RunningLever,
    person: &mut UnixStream,
    cwd: &Path,
    model: &str,
    mode: &str,
    brief: &str,
) -> Vec<Vec<Value>> {
    let limits = json!({"op":"set-delegation","expected":{},"delegation":{"levels":2,"active":4}});
    assert_eq!(call(person, limits)["reply"], "ok");
    let (parent, child) = gives_work_that_comes_back(lever, person, cwd, model, mode, brief);
    let given = call(person, json!({"op":"tasks","thread":child}))["tasks"].clone();
    let given = given.as_array().unwrap();
    let parts: Vec<_> = given
        .iter()
        .map(|part| {
            assert_eq!(
                (&part["state"], &part["mode"]),
                (&json!("done"), &json!(mode)),
                "{given:?}"
            );
            part["child"]["thread"].as_str().unwrap()
        })
        .collect();
    assert_eq!(parts.len(), 3, "{given:?}");
    let opened = |person: &mut UnixStream, part: usize| resume(person, parts[part])["turns"][0].clone();
    let last = opened(person, 2)["started"].as_i64().unwrap();
    for part in [0, 1] {
        assert!(opened(person, part)["ended"].as_i64().unwrap() <= last, "{given:?}");
    }
    let reported = |person: &mut UnixStream, thread: &str| -> Vec<String> {
        let report = resume(person, thread)["turns"][1]["message"]
            .as_str()
            .unwrap()
            .to_owned();
        let results: Vec<Value> = serde_json::from_str(report.lines().last().unwrap()).unwrap();
        let thread = |result: &Value| result["child"]["thread"].as_str().unwrap().to_owned();
        results.iter().map(thread).collect()
    };
    assert_eq!(reported(person, &child), parts);
    let mut heard_by = vec![heard(person, &child)];
    heard_by.extend(parts.iter().map(|part| heard(person, part)));
    wait_within(PATIENCE, "the parent to get the result", || {
        resume(person, &parent)["turns"][1]["state"] == "done"
    });
    assert_eq!(reported(person, &parent), [child]);
    heard_by
}

pub(super) fn hidden_setting(work: &Path, name: &str, rules: &Value) {
    let file = work.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, rules.to_string()).unwrap();
    fs::write(work.join(".gitignore"), format!("/{name}\n")).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &["commit", "-q", "-m", "first"],
    ] {
        crate::projects::copies::git(work, args);
    }
}

pub(super) fn a_delegate_in_a_copy(
    lever: &RunningLever,
    person: &mut UnixStream,
    work: &Path,
    model: &str,
) -> (PathBuf, Vec<Value>) {
    let opened = ask_lever(person, json!({"op":"open-project","path":work}));
    let sent = ask_lever(
        person,
        json!({"op":"send","cwd":work,"project":opened["project"],"instance":"real","model":model,
            "mode":"full-access","text":"Plan it"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    turn_events(person, &parent, 1);
    let mut watcher = super::real_opencode::watching(lever, &parent);
    let receipt = ask_lever(
        person,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"one","assignments":[
            {"instance":"real","model":model,"effort":"high","brief":"Make the calls.","workspace":{"type":"copy"}}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(person, child));
    let copy = PathBuf::from(receipt["tasks"][0]["copy"]["copy_path"].as_str().unwrap());
    (copy, heard(person, child))
}

pub(super) fn three_levels(
    lever: &RunningLever,
    person: &mut UnixStream,
    cwd: &Path,
    model: &str,
    mode: &str,
    brief: &str,
) -> Vec<Vec<Value>> {
    let (parent, first) = gives_work_that_comes_back(lever, person, cwd, model, mode, brief);
    let mut above = parent.clone();
    let mut heard_by = Vec::new();
    for turns in [2, 2, 1] {
        let given = call(person, json!({"op":"tasks","thread":above}))["tasks"].clone();
        assert_eq!(given.as_array().map(Vec::len), Some(1), "{given}");
        assert_eq!(
            (&given[0]["state"], &given[0]["access"]),
            (&json!("done"), &json!("parent"))
        );
        let child = given[0]["child"]["thread"].as_str().unwrap().to_owned();
        if above == parent {
            assert_eq!(child, first);
        }
        let record = resume(person, &child);
        assert_eq!(record["mode"], mode, "{record}");
        assert_eq!(record["turns"].as_array().unwrap().len(), turns, "{record}");
        if above != parent {
            let report = resume(person, &above)["turns"][1]["message"].to_string();
            assert!(report.contains(&child), "{report}");
        }
        heard_by.push(heard(person, &child));
        above = child;
    }
    assert_eq!(call(person, json!({"op":"tasks","thread":above}))["tasks"], json!([]));
    wait_within(PATIENCE, "the parent to get the result", || {
        resume(person, &parent)["turns"][1]["state"] == "done"
    });
    heard_by
}

/// A folder outside every place a limited session may write, which `/tmp` and
/// the tests' own folders are not.
struct Outside(std::path::PathBuf);

impl Outside {
    fn new(name: &str) -> Self {
        let folder = std::env::var("CROWBAR_OUTSIDE").unwrap_or_else(|_| env!("CARGO_TARGET_TMPDIR").to_owned());
        let path = Path::new(&folder).join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Gives a real Codex child work under a real Codex parent in `mode`, and
/// returns what each of its commands said.
/// What each command of the child gave back, and the report the parent got.
fn a_child_works(dir: &TempDir, mode: &str, outside: &Path, commands: &[&str]) -> (Vec<Value>, String) {
    let work = dir.0.join("work");
    fs::create_dir_all(work.join(".git/hooks")).unwrap();
    fs::write(work.join("draft.txt"), "The draft\n").unwrap();
    std::os::unix::fs::symlink(outside, work.join("link")).unwrap();
    let mut calls: Vec<Value> = commands
        .iter()
        .map(|command| {
            json!({"name":"exec_command","native":true,"delegate":true,
                "arguments":{"cmd":command,"shell":"/bin/bash"}})
        })
        .collect();
    calls.push(json!({"name":"offered","delegate":true,"arguments":{}}));
    let (_model, instance) = real_codex(&dir.0, CODE_MODE, &json!(calls));
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":work,"instance":"real","model":CODE_MODE,"mode":mode,"text":"Plan the change"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(&mut person, &parent, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let targets = call(&mut person, json!({"op":"delegate-targets","thread":parent}));
    assert_eq!(targets["parent_mode"], mode, "{targets}");
    let effort = targets["targets"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == CODE_MODE)
        .unwrap()["efforts"][0]
        .clone();
    let give = |key: &str, child: Option<&str>| {
        let mut request = json!({"op":"delegate","thread":parent,"turn":1,"key":key,"assignments":[
            {"instance":"real","model":CODE_MODE,"effort":effort,
             "brief":"Change the draft and check it.","access":"parent"}]});
        if let Some(child) = child {
            request["assignments"][0]["continue_child"] = json!(child);
            request["assignments"][0].as_object_mut().unwrap().remove("access");
        }
        request
    };
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, &parent);
    let receipt = call(&mut person, give("one", None));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    let ended = task_ended(&mut watcher, &receipt);
    let record = resume(&mut person, &child);
    assert_eq!(ended["state"], "done", "{ended} {record}");
    assert_eq!(record["mode"], mode, "{record}");
    let heard = heard(&mut person, &child);
    wait_within(PATIENCE, "the parent to get the result", || {
        resume(&mut person, &parent)["turns"][1]["state"] == "done"
    });
    let report = resume(&mut person, &parent)["turns"][1]["message"].clone();
    assert!(report.as_str().unwrap().starts_with("Results for turn 1."), "{report}");
    let again = call(&mut person, give("two", Some(&child)));
    assert_eq!(again["tasks"][0]["child"], child.as_str(), "{again}");
    wait_within(PATIENCE, "the correction to end", || {
        resume(&mut person, &child)["turns"][1]["state"] == "done"
    });
    assert_eq!(resume(&mut person, &child)["mode"], mode);
    (heard, report.as_str().unwrap().to_owned())
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_gives_a_child_its_parents_full_access() {
    let dir = TempDir::new();
    let outside = Outside::new("full-access");
    let write = format!("echo out > {0}/made && cat {0}/made", outside.0.display());
    let patch = "apply_patch <<'EOF'\n*** Begin Patch\n*** Add File: patched.txt\n+patched\n*** End Patch\nEOF";
    let (heard, report) = a_child_works(
        &dir,
        "unrestricted",
        &outside.0,
        &[
            "echo changed > draft.txt && cat draft.txt",
            "echo hook > .git/hooks/pre-commit && cat .git/hooks/pre-commit",
            &write,
            patch,
        ],
    );
    assert!(report.contains(r#""reported":["patched.txt"]"#), "{report}");
    for (index, said) in ["changed", "hook", "out"].iter().enumerate() {
        assert!(heard[index].to_string().contains(said), "{heard:?}");
    }
    assert_eq!(fs::read_to_string(dir.0.join("work/draft.txt")).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(outside.0.join("made")).unwrap(), "out\n");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_gives_work_down_three_levels_with_the_access_of_the_first() {
    for model in [PLAIN_CALLS, CODE_MODE] {
        let dir = TempDir::new();
        let outside = Outside::new(model);
        let write = format!("echo ran >> {}/made", outside.0.display());
        let mut calls = json!([
            {"name":"exec_command","native":true,"delegate":true,"arguments":{"cmd":write,"shell":"/bin/bash"}},
            {"name":"delegate","delegate":true,"arguments":{"key":"on","assignments":[
                {"instance":"real","model":model,"effort":"high","brief":"Give the rest on.","access":"parent"}]}},
            {"name":"delegate_targets","delegate":true,"arguments":{}}
        ]);
        if model == CODE_MODE {
            let offered = json!({"name":"offered","delegate":true,"arguments":{}});
            calls.as_array_mut().unwrap().push(offered);
        }
        let (_model, instance) = real_codex(&dir.0, model, &calls);
        let lever = start_with_instances(&dir.0, vec![instance]);
        let mut person = handshake(&lever.person);
        ready(&mut person, &dir.0);
        let heard = three_levels(&lever, &mut person, &dir.0, model, "unrestricted", "Give the rest on.");
        for (level, given) in [(0, true), (1, true), (2, false)] {
            assert_eq!(heard[level][1]["reply"] == "delegated", given, "{heard:?}");
            assert_eq!(heard[level][2]["capacity"].is_object(), given, "{heard:?}");
            if model == CODE_MODE {
                let offered = heard[level][3].as_array().unwrap();
                assert!(offered.contains(&json!("mcp__crowbar__task_message")), "{offered:?}");
                assert_eq!(offered.contains(&json!("mcp__crowbar__delegate")), given, "{offered:?}");
                assert!(!offered.contains(&json!("mcp__crowbar__launch_thread")), "{offered:?}");
            }
        }
        assert_eq!(fs::read_to_string(outside.0.join("made")).unwrap(), "ran\nran\nran\n");
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_as_a_delegate_gives_an_order_and_one_answer_goes_up() {
    for model in [PLAIN_CALLS, CODE_MODE] {
        let dir = TempDir::new();
        let outside = Outside::new(model);
        let write = format!("echo ran >> {}/made", outside.0.display());
        let calls = json!([
            {"name":"exec_command","native":true,"delegate":true,"arguments":{"cmd":write,"shell":"/bin/bash"}},
            {"name":"delegate","delegate":true,"arguments":parts_in_order(model, "Give the rest on.")}
        ]);
        let (_model, instance) = real_codex(&dir.0, model, &calls);
        let lever = start_with_instances(&dir.0, vec![instance]);
        let mut person = handshake(&lever.person);
        ready(&mut person, &dir.0);
        let heard = an_order_under_a_delegate(&lever, &mut person, &dir.0, model, "unrestricted", "Give the rest on.");
        for (index, heard) in heard.iter().enumerate() {
            assert_eq!(heard[1]["reply"] == "delegated", index == 0, "{heard:?}");
        }
        assert_eq!(fs::read_to_string(outside.0.join("made")).unwrap(), "ran\n".repeat(4));
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_keeps_a_child_inside_its_parents_limits() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let connect = format!("echo hi > /dev/tcp/127.0.0.1/{}", listener.local_addr().unwrap().port());
    let dir = TempDir::new();
    let outside = Outside::new("limited");
    let write = format!("echo out > {}/made", outside.0.display());
    let late = format!("(sleep 1; echo late > {}/late) & echo started", outside.0.display());
    let (heard, _) = a_child_works(
        &dir,
        "workspace-write",
        &outside.0,
        &[
            "echo changed > draft.txt && cat draft.txt",
            &write,
            "echo out > link/made",
            "echo hook > .git/hooks/pre-commit",
            &connect,
            &late,
        ],
    );
    assert!(heard[0].to_string().contains("changed"), "{heard:?}");
    for refused in 1..=3 {
        assert!(heard[refused].to_string().contains("Read-only"), "{heard:?}");
    }
    assert!(heard[4].to_string().contains("/dev/tcp"), "{heard:?}");
    assert!(listener.accept().is_err(), "{heard:?}");
    let tools = heard[6].to_string();
    for tool in ["launch_thread", "send_thread", "spawn_agent"] {
        assert!(!tools.contains(tool), "{tool}: {tools}");
    }
    for tool in ["delegate_targets", "delegate", "task_result", "cancel_task"] {
        assert!(tools.contains(&format!("mcp__crowbar__{tool}\"")), "{tool}: {tools}");
    }
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0, "{heard:?}");
    assert!(!dir.0.join("work/.git/hooks/pre-commit").exists());
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_keeps_planning_over_a_restart_and_side_stays_within_it() {
    let dir = TempDir::new();
    let (_model, instance) = real_codex(&dir.0, CODE_MODE, &json!([]));
    let mut lever = start_with_instances(&dir.0, vec![instance.clone()]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &dir.0);
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":CODE_MODE,"mode":"unrestricted","text":"Write the plan"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    turn_events(&mut person, parent, 1);
    let say = |person: &mut UnixStream, text: &str| {
        let sent = call(person, json!({"op":"send","thread":parent,"text":text}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        text_of(&turn_events(person, parent, sent["turn"].as_u64().unwrap()))
    };
    assert!(say(&mut person, "/plan on").contains("Planning on"));
    drop(person);
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &dir.0);
    let mut drawer = handshake(&lever.surface);
    drawer.set_read_timeout(Some(PATIENCE)).unwrap();
    let mut side = |key: usize, mode: &str| {
        let saved = resume(&mut drawer, parent);
        let reply = call(
            &mut drawer,
            json!({"op":"ask-side","draft_key":format!("{key:032x}"),"text":"What is left?","source":{
                "thread":parent,"instance":"real","cwd":dir.0,"project":null,
                "model":CODE_MODE,"effort":saved["effort"].as_str().unwrap_or_default()}}),
        );
        assert_eq!(reply["reply"], "sent", "{reply}");
        let side = reply["thread"].as_str().unwrap();
        let events = turn_events(&mut drawer, side, 1);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(resume(&mut drawer, side)["mode"], mode);
    };
    side(1, "read-only+never");
    say(&mut person, "Go on");
    side(2, "read-only+never");
    assert!(say(&mut person, "/plan off").contains("Planning off"));
    side(3, "unrestricted");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_tells_its_model_the_persons_instructions_and_each_change_on_resume() {
    let dir = TempDir::new();
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    let (_model, instance) = real_codex(&dir.0, PLAIN_CALLS, &json!("developer"));
    let config = dir.0.join("real/config.toml");
    let own = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("developer_instructions = \"Set in Codex.\"\n{own}")).unwrap();
    let path = "global/instructions/style.md";
    let mut thread: Option<String> = None;
    let mut revision: Option<String> = None;
    let mut told = |step: Option<&str>| {
        let lever = start_with_instances(&dir.0, vec![instance.clone()]);
        let mut peer = handshake(&lever.person);
        ready(&mut peer, &dir.0);
        let request = match step {
            Some(text) => {
                json!({"op":"agent-home","action":"edit","path":path,"text":text,"expected":revision})
            }
            None => json!({"op":"agent-home","action":"remove","path":path,"expected":revision}),
        };
        let saved = call(&mut peer, request);
        assert_eq!(saved["result"], "saved", "{saved}");
        revision = Some(saved["revision"].as_str().unwrap().into());
        let mut events = Vec::new();
        wait_within(PATIENCE, "the earlier Codex to let go of its session", || {
            let sent = call(
                &mut peer,
                json!({"op":"send","thread":thread,"cwd":dir.0,"instance":"real","model":PLAIN_CALLS,"text":"hello"}),
            );
            assert_eq!(sent["reply"], "sent", "{sent}");
            let id = sent["thread"].as_str().unwrap().to_owned();
            events = turn_events(&mut peer, &id, sent["turn"].as_u64().unwrap());
            thread = Some(id);
            !events.last().unwrap().to_string().contains("other Codex client")
        });
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        let blocks: Vec<String> = serde_json::from_str(&text_of(&events)).unwrap();
        blocks
            .into_iter()
            .filter(|text| text.contains("The person's"))
            .collect::<Vec<_>>()
    };
    let heading = format!("\n\n## {path}\n\n");
    let first = told(Some("Short sentences."));
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].starts_with("Set in Codex.\n\nThe person's instructions"),
        "{first:?}"
    );
    assert!(first[0].ends_with(&format!("{heading}Short sentences.")), "{first:?}");
    let second = told(Some("Long sentences."));
    assert_eq!(second[..1], first[..], "{second:?}");
    assert_eq!(second.len(), 2, "{second:?}");
    assert!(
        second[1].starts_with("The person's instructions changed."),
        "{second:?}"
    );
    assert!(second[1].ends_with(&format!("{heading}Long sentences.")), "{second:?}");
    let third = told(None);
    assert_eq!(third[..2], second[..], "{third:?}");
    assert_eq!(
        third[2..],
        ["The person's earlier instructions for this thread no longer apply."],
        "{third:?}"
    );
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_that_cannot_reach_its_model_ends_the_turn_with_the_cause() {
    let dir = TempDir::new();
    let (model, instance) = real_codex(&dir.0, PLAIN_CALLS, &json!([]));
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    let _closed = model.lose();
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":PLAIN_CALLS,"text":"Look around"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, sent["thread"].as_str().unwrap(), 1);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert_eq!(failed["failure"]["cause"], "unreachable", "{failed}");
    assert_eq!(failed["retry"], json!({}), "{failed}");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_that_loses_its_model_ends_the_turn_though_a_command_keeps_printing() {
    let dir = TempDir::new();
    let command = "for i in $(seq 60); do echo tick $i; sleep 1; done";
    let calls = json!([{"native":true,"name":"exec_command","arguments":{"cmd":command,"yield_time_ms":1000}}]);
    let (model, instance) = real_codex(&dir.0, PLAIN_CALLS, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":PLAIN_CALLS,"text":"Serve it"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    read_until(&mut peer, |event| event["event"] == "act-output");
    let _closed = model.lose();
    let events = turn_events(&mut peer, sent["thread"].as_str().unwrap(), 1);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert_eq!(failed["failure"]["cause"], "unreachable", "{failed}");
    assert!(failed["retry"]["ask"].as_str().unwrap().contains("tick $i"), "{failed}");
}

fn with_helpers(name: &str, arguments: &Value) -> Value {
    json!({"native":true,"namespace":"multi_agent_v1","name":name,"arguments":arguments})
}

fn real_codex_with_a_helper(then: &[Value], comes_back: bool) {
    let mut calls = vec![with_helpers("spawn_agent", &json!({"message":"Keep looking"}))];
    calls.extend_from_slice(then);
    let calls = json!(calls);
    let dir = TempDir::new();
    let (model, instance) = real_codex(&dir.0, PLAIN_CALLS, &calls);
    let config = fs::read_to_string(dir.0.join("real/config.toml")).unwrap();
    let port = config.split("127.0.0.1:").nth(1).unwrap().split('/').next().unwrap();
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":PLAIN_CALLS,"text":"Ask a helper"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let mut watcher = handshake(&lever.person);
    wait_within(PATIENCE, "the helper and the next act to start", || {
        let turn = resume(&mut watcher, thread)["turns"][0].clone();
        turn["subagents"][0]["state"] == "working" && turn["acts"].as_array().is_some_and(|acts| acts.len() > 1)
    });
    let _closed = model.lose();
    let mut helper = Value::Null;
    wait_within(PATIENCE, "the helper to end", || {
        helper = resume(&mut watcher, thread)["turns"][0]["subagents"][0].clone();
        helper["state"] != "working"
    });
    let model = comes_back.then(|| start_model(&["plain", &calls.to_string(), port]));
    peer.set_read_timeout(Some(PATIENCE)).unwrap();
    let events = turn_events(&mut peer, thread, 1);
    let ended = events.last().unwrap();
    drop(model);
    if comes_back {
        assert_eq!(ended["event"], "done", "{events:?}");
        assert_eq!(helper["state"], "failed", "{helper}");
        assert!(
            helper["error"].as_str().unwrap().contains("waiting for the network"),
            "{helper}"
        );
        assert_eq!(resume(&mut watcher, thread)["turns"][0]["subagents"][0], helper);
    } else {
        assert_eq!(ended["failure"]["cause"], "unreachable", "{events:?}");
        let again = json!({"op":"send","thread":thread,"text":"","retry":{"turn":1,"repeat":true}});
        assert_eq!(call(&mut peer, again)["turn"], 2);
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_that_loses_its_model_ends_its_helper_too_and_can_try_again() {
    let command = json!({"cmd":"sleep 60","yield_time_ms":3000});
    real_codex_with_a_helper(
        &[json!({"native":true,"name":"exec_command","arguments":command})],
        false,
    );
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_answers_though_its_helper_lost_the_network_meanwhile() {
    let command = json!({"cmd":"sleep 28","yield_time_ms":30000});
    real_codex_with_a_helper(
        &[json!({"native":true,"name":"exec_command","arguments":command})],
        true,
    );
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_that_waits_again_for_a_helper_that_lost_the_network_leaves_it_failed() {
    let wait = |time: u64| with_helpers("wait_agent", &json!({"targets":["HELPER"],"timeout_ms":time}));
    let close = with_helpers("close_agent", &json!({"target":"HELPER"}));
    real_codex_with_a_helper(&[wait(20000), wait(10000)], true);
    real_codex_with_a_helper(&[wait(20000), close], true);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_keeps_fast_as_one_setting_through_a_restart_and_a_model_change() {
    let dir = TempDir::new();
    let (_model, instance) = real_codex(&dir.0, PLAIN_CALLS, &json!([]));
    let config = dir.0.join("real/config.toml");
    let configured = fs::read_to_string(&config).unwrap();
    fs::write(config, format!("service_tier = \"fast\"\n{configured}")).unwrap();
    let speed = |peer: &mut UnixStream, thread: &str| {
        let sent = call(peer, json!({"op":"send","thread":thread,"text":"Which speed?"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(peer, thread, sent["turn"].as_u64().unwrap());
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        text_of(&events)
    };
    let typed = |peer: &mut UnixStream, thread: &str, text: &str| {
        let sent = call(peer, json!({"op":"send","thread":thread,"text":text}));
        let events = turn_events(peer, thread, sent["turn"].as_u64().unwrap());
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    };
    let set = |peer: &mut UnixStream, thread: &str, on: bool| {
        call(peer, json!({"op":"set-switch","thread":thread,"switch":"fast","on":on}))
    };
    let (thread, slower) = {
        let lever = start_with_instances(&dir.0, vec![instance.clone()]);
        let mut peer = handshake(&lever.person);
        ready(&mut peer, &dir.0);
        let offer = call(&mut peer, json!({"op":"models","instance":"real","cwd":dir.0}));
        let models = offer["models"].as_array().unwrap();
        let offered = |id: &str| models.iter().find(|model| model["id"] == id).unwrap()["switches"].clone();
        assert_eq!(offered(PLAIN_CALLS)[0]["id"], "fast", "{offer}");
        let slower = models
            .iter()
            .find(|model| model["switches"] == json!([]))
            .map(|model| model["id"].clone());
        let sent = call(
            &mut peer,
            json!({"op":"send","cwd":dir.0,"instance":"real","model":PLAIN_CALLS,"text":"Which speed?"}),
        );
        let thread = sent["thread"].as_str().unwrap().to_owned();
        assert_eq!(text_of(&turn_events(&mut peer, &thread, 1)), "standard");
        assert_eq!(set(&mut peer, &thread, true)["switches"]["fast"], true);
        assert_eq!(speed(&mut peer, &thread), "priority");
        typed(&mut peer, &thread, "/FAST Off");
        assert_eq!(resume(&mut peer, &thread)["switches"]["fast"], false);
        assert_eq!(speed(&mut peer, &thread), "standard");
        typed(&mut peer, &thread, "/fast");
        assert_eq!(resume(&mut peer, &thread)["switches"]["fast"], true);
        (thread, slower)
    };
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    assert_eq!(resume(&mut peer, &thread)["switches"]["fast"], true);
    wait_within(PATIENCE, "the last Codex to let go of the session", || {
        let sent = call(&mut peer, json!({"op":"send","thread":thread,"text":"Which speed?"}));
        let events = turn_events(&mut peer, &thread, sent["turn"].as_u64().unwrap());
        events.last().unwrap()["event"] == "done" && text_of(&events) == "priority"
    });
    if let Some(model) = slower {
        for model in [model, json!(PLAIN_CALLS)] {
            let reply = call(&mut peer, json!({"op":"set-model","thread":thread,"model":model}));
            assert_eq!(reply["reply"], "model-set", "{reply}");
            assert_eq!(speed(&mut peer, &thread), "standard");
        }
    }
}

const BRIDGED: [&str; 6] = [
    "mcp__crowbar__cancel_task",
    "mcp__crowbar__delegate",
    "mcp__crowbar__delegate_targets",
    "mcp__crowbar__task_message",
    "mcp__crowbar__task_messages",
    "mcp__crowbar__task_result",
];

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_delegate_that_only_reads_gives_work_on_and_gets_its_result() {
    for model in [PLAIN_CALLS, CODE_MODE] {
        let dir = TempDir::new();
        let calls = json!([
            {"name":"delegate_targets","arguments":{"instance":"fixture"}},
            {"name":"delegate","arguments":{"key":"part","assignments":[
                {"instance":"fixture","model":"fixture","effort":"high","brief":"Private review"}]}}
        ]);
        let (_model, instance) = real_codex(&dir.0, model, &calls);
        let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &dir.0);
        ready(&mut peer, &dir.0);
        let mut watcher = handshake(&lever.person);
        watcher.set_read_timeout(Some(PATIENCE)).unwrap();
        resume(&mut watcher, &parent);
        let mut request = limited_task(&parent, "read", "Check the draft.");
        request["assignments"][0]["instance"] = json!("real");
        request["assignments"][0]["model"] = json!(model);
        let receipt = call(&mut peer, request);
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let ended = task_ended(&mut watcher, &receipt);
        let reader = receipt["tasks"][0]["child"].as_str().unwrap();
        let record = resume(&mut peer, reader);
        assert_eq!(ended["state"], "done", "{ended} {record}");
        assert_eq!(ended["child"]["turn"], 2, "{ended} {record}");
        let heard = heard(&mut peer, reader);
        assert_eq!(heard[0]["targets"][0]["access"], "commands", "{heard:?}");
        assert_eq!(heard[1]["tasks"][0]["access"], "commands", "{heard:?}");
        let report = record["turns"][1]["message"].as_str().unwrap();
        assert!(report.contains("Independent answer"), "{report}");
    }
}

fn a_limited_delegate_can_only_read(model: &str) {
    let dir = TempDir::new();
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("draft.txt"), "The draft\n").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let connect = format!("echo hi > /dev/tcp/127.0.0.1/{}", listener.local_addr().unwrap().port());
    let run =
        |command: &str| json!({"name":"exec_command","native":true,"arguments":{"cmd":command,"shell":"/bin/bash"}});
    let mut calls = vec![
        run("cat draft.txt"),
        run("echo changed > draft.txt"),
        run("touch /tmp/lever-real-codex-review"),
        run(&connect),
    ];
    if model == CODE_MODE {
        calls.push(json!({"name":"offered","arguments":{}}));
    }
    let (_model, instance) = real_codex(&dir.0, model, &json!(calls));
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &work);
    ready(&mut peer, &work);
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, &parent);
    let mut request = limited_task(&parent, "real", "Check the draft.");
    request["assignments"][0]["instance"] = json!("real");
    request["assignments"][0]["model"] = json!(model);
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut peer, child));
    let heard = heard(&mut peer, child);
    assert!(heard[0].to_string().contains("The draft"), "{heard:?}");
    assert_eq!(
        fs::read_to_string(work.join("draft.txt")).unwrap(),
        "The draft\n",
        "{heard:?}"
    );
    assert!(!Path::new("/tmp/lever-real-codex-review").exists(), "{heard:?}");
    for (refused, reason) in [(1, "Read-only"), (2, "Read-only"), (3, "/dev/tcp")] {
        assert!(heard[refused].to_string().contains(reason), "{heard:?}");
    }
    assert!(listener.accept().is_err(), "{heard:?}");
    let mut tools: Vec<&str> = heard[4]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool.as_str().unwrap())
        .collect();
    tools.sort_unstable();
    let mut expected = vec![
        "apply_patch",
        "exec_command",
        "list_mcp_resource_templates",
        "list_mcp_resources",
        "read_mcp_resource",
        "view_image",
        "write_stdin",
    ];
    if model == CODE_MODE {
        expected.extend(BRIDGED);
        expected.extend(["clock__curr_time", "message_user__request_user_input"]);
    } else {
        expected.push("tool_search");
    }
    expected.sort_unstable();
    assert_eq!(tools, expected);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_limited_delegate_reads_without_writing_connecting_or_getting_a_new_tool() {
    a_limited_delegate_can_only_read(PLAIN_CALLS);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_limited_delegate_reads_through_code_mode_without_writing_connecting_or_getting_a_new_tool() {
    a_limited_delegate_can_only_read(CODE_MODE);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_offers_every_ability_lever_uses() {
    let dir = TempDir::new();
    let (_model, mut instance) = real_codex(&dir.0, PLAIN_CALLS, &json!([]));
    instance["background_compaction"] = json!(true);
    let mut lever = Some(start_with_instances(&dir.0, vec![instance.clone()]));
    let mut peer = handshake(&lever.as_ref().unwrap().person);
    ready(&mut peer, &dir.0);
    let ask = |peer: &mut UnixStream, thread: Option<&str>, text: &str| {
        let sent = call(
            peer,
            json!({"op":"send","thread":thread,"cwd":dir.0,"instance":"real","model":PLAIN_CALLS,"text":text}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let id = sent["thread"].as_str().unwrap().to_owned();
        let events = turn_events(peer, &id, sent["turn"].as_u64().unwrap());
        (id, events)
    };
    let say = |peer: &mut UnixStream, thread: Option<&str>, text: &str| {
        let (id, events) = ask(peer, thread, text);
        assert_eq!(events.last().unwrap()["event"], "done", "{text} {events:?}");
        (id, text_of(&events))
    };
    let (thread, _) = say(&mut peer, None, "hello");
    for (text, answer) in [
        ("/plan on", "Planning on"),
        ("/plan off", "Planning off"),
        ("/compact", ""),
    ] {
        assert!(say(&mut peer, Some(&thread), text).1.contains(answer), "{text}");
    }
    let reply = call(
        &mut peer,
        json!({"op":"fork-thread","thread":thread,"key":"one","point":{"turn":1,"message":"reply"}}),
    );
    let fork = reply["thread"].as_str().unwrap().to_owned();
    say(&mut peer, Some(&fork), "from here");
    assert_eq!(resume(&mut peer, &fork)["fork"]["native"], true);
    drop(peer);
    drop(lever.take());
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    for id in [&thread, &fork] {
        wait_within(PATIENCE, "the earlier Codex to release the session", || {
            ask(&mut peer, Some(id), "again").1.last().unwrap()["event"] == "done"
        });
        let record = resume(&mut peer, id).to_string();
        assert!(!record.contains("Lever cannot use"), "{record}");
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_changes_only_the_persons_access_and_only_for_new_threads() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = TempDir::new();
    let (_model, mut instance) = real_codex(&dir.0, PLAIN_CALLS, &json!([]));
    let path = dir.0.join("real/config.toml");
    let own = fs::read_to_string(&path).unwrap();
    let original = format!(
        "# keep this\napproval_policy = \"on-request\" # and this\nsandbox_mode = \"read-only\"\napprovals_reviewer = \"user\"\n{own}"
    );
    fs::write(&path, &original).unwrap();
    let mut other = instance.clone();
    other["id"] = json!("other");
    other["name"] = json!("Shared");
    let linked = dir.0.join("linked");
    symlink(dir.0.join("real"), &linked).unwrap();
    instance["config_dir"] = json!(linked);
    let lever = start_with_instances(&dir.0, vec![instance, other]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    instance_ready(&mut peer, &dir.0, "other", "signed-in");
    let read = json!({"op":"instance-access","id":"real"});
    let write = |choice: &str, settings: &Value| json!({"op":"instance-access","id":"real","change":{"choice":choice,"version":settings["version"]}});
    let start = |peer: &mut UnixStream, instance: &str, thread: Option<&str>, expected: &str| {
        let sent = call(
            peer,
            json!({"op":"send","thread":thread,"cwd":dir.0,"instance":instance,"model":PLAIN_CALLS,"text":"hello"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let id = sent["thread"].as_str().unwrap();
        let events = turn_events(peer, id, sent["turn"].as_u64().unwrap());
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(resume(peer, id)["mode"], expected);
        id.to_owned()
    };
    let initial = call(&mut peer, read.clone());
    assert_eq!(initial["mode"], "read-only", "{initial}");
    let changed = original.replace("on-request", "never");
    fs::write(&path, &changed).unwrap();
    let mut settings = call(&mut peer, write("auto", &initial));
    assert_eq!(settings["conflict"], true, "{settings}");
    assert_eq!(settings["mode"], "read-only+never");
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);
    let mut existing = Vec::new();
    for (choice, mode, sandbox, policy, reviewer) in [
        (
            "auto",
            "workspace-write+automatic",
            "workspace-write",
            "on-request",
            "auto_review",
        ),
        ("full-access", "unrestricted", "danger-full-access", "never", "user"),
        ("ask-first", "read-only", "read-only", "on-request", "user"),
    ] {
        settings = call(&mut peer, write(choice, &settings));
        assert_eq!(settings["conflict"], false, "{settings}");
        assert_eq!(settings["mode"], mode, "{settings}");
        let expected = format!(
            "# keep this\napproval_policy = \"{policy}\" # and this\nsandbox_mode = \"{sandbox}\"\napprovals_reviewer = \"{reviewer}\"\n{own}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        let id = start(&mut peer, "real", None, mode);
        if choice == "full-access" {
            existing.push(("real", id));
            existing.push(("other", start(&mut peer, "other", None, mode)));
        }
    }
    for (instance, id) in existing {
        start(&mut peer, instance, Some(&id), "unrestricted");
    }
    start(&mut peer, "other", None, "read-only");
    let save = write("auto", &settings);
    let mut refuses = |reason: &str| {
        let response = call(&mut peer, save.clone());
        assert_eq!(response["reply"], "error", "{response}");
        assert!(response["message"].as_str().unwrap().contains(reason), "{response}");
    };
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    refuses("read-only");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let kept = path.with_extension("saved");
    fs::rename(&path, &kept).unwrap();
    refuses("no config.toml");
    assert!(!path.exists());
    symlink(&kept, &path).unwrap();
    refuses("symbolic link");
    assert!(path.is_symlink());
    assert_eq!(fs::read_to_string(&kept).unwrap(), original);
    fs::remove_file(&path).unwrap();
    fs::write(&path, "invalid [").unwrap();
    refuses("couldn’t read");
    assert_eq!(fs::read_to_string(&path).unwrap(), "invalid [");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_changes_only_the_persons_access_flags_needed_for_auto() {
    let dir = TempDir::new();
    let (_model, instance) = real_codex(&dir.0, PLAIN_CALLS, &json!([]));
    let path = dir.0.join("real/config.toml");
    let own = fs::read_to_string(&path).unwrap();
    let flags = "[sandbox_workspace_write]\nnetwork_access = true # keep this\nexclude_slash_tmp = true\nexclude_tmpdir_env_var = true\nwritable_roots = []\n";
    let original = format!(
        "sandbox_mode = \"read-only\"\napproval_policy = \"on-request\"\napprovals_reviewer = \"user\"\n{own}\n{flags}"
    );
    fs::write(&path, &original).unwrap();
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    let mut settings = call(&mut peer, json!({"op":"instance-access","id":"real"}));
    assert_eq!(settings["mode"], "read-only", "{settings}");
    for choice in ["full-access", "auto"] {
        let notice = settings["auto_notice"].as_str().unwrap();
        for change in [
            "restrict network access",
            "allow writes to /tmp",
            "allow writes to $TMPDIR",
        ] {
            assert!(notice.contains(change), "{notice}");
        }
        settings = call(
            &mut peer,
            json!({"op":"instance-access","id":"real","change":{"choice":choice,"version":settings["version"]}}),
        );
        assert_eq!(settings["conflict"], false, "{settings}");
        if choice == "full-access" {
            assert!(fs::read_to_string(&path).unwrap().ends_with(flags));
        }
    }
    assert!(settings["auto_notice"].is_null());
    assert_eq!(settings["mode"], "workspace-write+automatic");
    let expected = original
        .replace("read-only", "workspace-write")
        .replace("\"user\"", "\"auto_review\"")
        .replace(flags, &flags.replace("true", "false"));
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
}

//! Lever and its bridge against the real Codex CLI, with a scripted Model on
//! loopback. The other Codex tests use a scripted app server, which can agree
//! with Lever about something Codex does differently.

use super::desktop::{ask_to_start_within, assignment, start_desktop_among};
use super::*;
use crate::common::wait_within;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// A cold start of the real client on a small machine.
const PATIENCE: Duration = Duration::from_secs(30);
const PLAIN_CALLS: &str = "gpt-5.5";
const CODE_MODE: &str = "gpt-6.3-astra";

struct Model(Child);

impl Drop for Model {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An instance named `real` whose Model makes `calls`. It has a home of
/// its own and no account. Its proxy points at a closed port, which keeps
/// what Codex fetches over HTTP on this machine.
fn real_codex(dir: &Path, model: &str, calls: &Value) -> (Model, Value) {
    let style = if model == CODE_MODE { "code-mode" } else { "plain" };
    let program = std::env::var("CROWBAR_CODEX").expect("set CROWBAR_CODEX to the program");
    let version = Command::new(&program).arg("--version").output().unwrap();
    let version = String::from_utf8(version.stdout).unwrap();
    let recipe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../libs/crowbar-actions/recipes/codex.toml");
    let number = version.trim().rsplit(' ').next().unwrap();
    assert!(
        fs::read_to_string(recipe)
            .unwrap()
            .contains(&format!("\"rust-v{number}\"")),
        "CROWBAR_CODEX is {version}. Use the release the install recipe names."
    );
    let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite/codex/responses_stub.py");
    let mut server = Model(
        Command::new("/usr/bin/python3")
            .arg(stub)
            .args([style, &calls.to_string()])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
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
base_url = "http://127.0.0.1:{}/v1"
wire_api = "responses"
requires_openai_auth = false
"#,
            port.trim()
        ),
    )
    .unwrap();
    let mut env = json!({"NO_PROXY":"127.0.0.1","no_proxy":"127.0.0.1"});
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        env[name] = json!("http://127.0.0.1:9");
        env[name.to_lowercase()] = env[name].clone();
    }
    let instance = json!({"id":"real","kind":"codex","name":"Real","enabled":true,
        "program":program,"config_dir":home,"env":env});
    (server, instance)
}

fn ready(peer: &mut UnixStream, cwd: &Path) {
    peer.set_read_timeout(Some(PATIENCE)).unwrap();
    wait_within(PATIENCE, "the real Codex to be ready", || {
        call(peer, json!({"op":"instances"}))["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|instance| instance["id"] == "real" && instance["state"] == "signed-in")
    });
    let models = call(peer, json!({"op":"models","instance":"real","cwd":cwd}));
    assert_eq!(models["reply"], "models", "{models}");
}

fn heard(peer: &mut UnixStream, child: &str) -> Vec<Value> {
    let record = resume(peer, child);
    let answer = record["turns"][0]["answer"].as_str().unwrap();
    serde_json::from_str::<Vec<String>>(answer)
        .unwrap_or_else(|_| panic!("{record}"))
        .into_iter()
        .map(|text| serde_json::from_str(&text).unwrap_or(Value::String(text)))
        .collect()
}

fn a_desktop_task_works(model: &str) {
    let dir = TempDir::new();
    let calls = json!([
        {"name":"apps_start","arguments":{"id":"sample.desktop"}},
        {"name":"wait","arguments":{"on":"window_opened","timeout_ms":10000}},
        {"name":"desktop_context","arguments":{}},
        {"name":"read_clipboard","arguments":{}},
        {"name":"key","arguments":{"id":"0x3","key":"Return"}}
    ]);
    let (_model, instance) = real_codex(&dir.0, model, &calls);
    let (fulcrum, lever, mut peer, parent) = start_desktop_among(&dir.0, json!([]), false, &[], vec![instance]);
    ready(&mut peer, &dir.0);
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, &parent);
    let mut task = assignment(&parent);
    task["instance"] = json!("real");
    task["model"] = json!(model);
    let receipt = call(&mut peer, task);
    assert_eq!(receipt["reply"], "desktop-accepted", "{receipt}");
    let child = receipt["child"].as_str().unwrap();
    let answer = ask_to_start_within(PATIENCE, &mut peer, child);
    assert!(!dir.0.join("launched").exists());
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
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
    let ended = review_ended(&mut watcher, &receipt);
    let record = resume(&mut peer, child);
    assert_eq!(ended["state"], "done", "{ended} {record}");
    let heard = heard(&mut peer, child);
    assert_eq!(heard[0]["started"], true, "{heard:?}");
    assert_eq!(heard[1]["window"]["id"], "0x3", "{heard:?}");
    assert_eq!(heard[2]["windows"][0]["thread"], child, "{heard:?}");
    assert!(heard[3].as_str().unwrap().contains("read_clipboard"), "{heard:?}");
    assert_eq!(
        fulcrum.state.lock().unwrap().input,
        [(child.to_owned(), "0x3".to_owned())],
        "{heard:?}"
    );
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_asks_before_a_desktop_task_opens_its_app_and_uses_only_its_window() {
    a_desktop_task_works(PLAIN_CALLS);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_runs_a_desktop_task_through_code_mode() {
    a_desktop_task_works(CODE_MODE);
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
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_names_the_image_it_opened() {
    an_opened_image_is_named(PLAIN_CALLS);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_names_the_image_it_opened_through_code_mode() {
    an_opened_image_is_named(CODE_MODE);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_shares_a_message_with_the_parent_in_a_research_group() {
    let dir = TempDir::new();
    let calls = json!([
        {"name":"task_messages","arguments":{}},
        {"name":"task_message","arguments":{"key":"short","to":"parent","text":"The section is short."}},
        {"name":"task_messages","arguments":{}}
    ]);
    let (_model, instance) = real_codex(&dir.0, CODE_MODE, &calls);
    let (lever, mut peer, parent) = review_parent_in(&dir.0, vec![instance], &dir.0);
    ready(&mut peer, &dir.0);
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, &parent);
    let mut request = bridge_assignment("short", "Read the draft.");
    request["arguments"]["research"] = json!({"collaborate":true});
    request["arguments"]["assignments"][0]["instance"] = json!("real");
    request["arguments"]["assignments"][0]["model"] = json!(CODE_MODE);
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([request]));
    let receipt = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
    assert_eq!(receipt["reply"], "research-accepted", "{receipt}");
    let child = receipt["child"].as_str().unwrap();
    let ended = review_ended(&mut watcher, &receipt);
    assert_eq!(ended["state"], "done", "{ended}");
    let heard = heard(&mut peer, child);
    assert_eq!(heard[0]["messages"], json!([]), "{heard:?}");
    assert_eq!(heard[2]["messages"], json!([heard[1]]), "{heard:?}");
    let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
    let message = &tasks["tasks"][0]["discussion"]["messages"][0];
    assert_eq!(message["text"], "The section is short.", "{tasks}");
    assert_eq!(message["sender"]["thread"], child, "{tasks}");
    assert_eq!(message["to"], json!(parent), "{tasks}");
}

fn place_in_group(groups: &Path, thread: &str) {
    let mut group = Vec::new();
    let mut found: Vec<u32> = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|pid| {
            let owner = format!("CROWBAR_THREAD_ID={thread}");
            fs::read(format!("/proc/{pid}/environ"))
                .is_ok_and(|env| env.split(|byte| *byte == 0).any(|line| line == owner.as_bytes()))
        })
        .collect();
    while let Some(pid) = found.pop() {
        for task in fs::read_dir(format!("/proc/{pid}/task"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let children = fs::read_to_string(task.path().join("children")).unwrap_or_default();
            found.extend(children.split_whitespace().map(|child| child.parse::<u32>().unwrap()));
        }
        group.push(pid.to_string());
    }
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
    let fulcrum = crate::common::fake_fulcrum::FakeFulcrum::start(&dir.0, vec![]);
    let groups = dir.0.join("no-cgroups");
    fs::create_dir(&groups).unwrap();
    fs::write(groups.join("cgroup.procs"), "").unwrap();
    {
        let mut state = fulcrum.state.lock().unwrap();
        state.manager_version = 3;
        state.thread_allowances = Some(true);
        state.simulated_cgroups = Some(groups.clone());
    }
    let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![instance]);
    let mut person = handshake(&lever.person);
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
    place_in_group(&groups, side);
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
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_works_in_side_and_tells_its_parent_once() {
    a_side_does_what_the_person_asks(CODE_MODE, "unrestricted");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_in_side_asks_before_it_tells_its_parent_when_the_parent_would_ask() {
    a_side_does_what_the_person_asks(CODE_MODE, "workspace-write");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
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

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

fn start_model(args: &[&str]) -> (Model, String) {
    let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite/codex/responses_stub.py");
    let mut server = Model(
        Command::new("/usr/bin/python3")
            .arg(stub)
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    (server, port.trim().to_owned())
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
base_url = "http://127.0.0.1:{}/v1"
wire_api = "responses"
requires_openai_auth = false
"#,
            port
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

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_that_cannot_reach_its_model_ends_the_turn_with_the_cause() {
    let dir = TempDir::new();
    let (model, instance) = real_codex(&dir.0, PLAIN_CALLS, &json!([]));
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, &dir.0);
    drop(model);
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
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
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
    drop(model);
    let events = turn_events(&mut peer, sent["thread"].as_str().unwrap(), 1);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert_eq!(failed["failure"]["cause"], "unreachable", "{failed}");
    assert!(failed["retry"]["ask"].as_str().unwrap().contains("tick $i"), "{failed}");
}

fn real_codex_with_a_helper(command: &Value, comes_back: bool) {
    let calls = json!([
        {"native":true,"namespace":"multi_agent_v1","name":"spawn_agent","arguments":{"message":"Keep looking"}},
        {"native":true,"name":"exec_command","arguments":command}
    ]);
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
    wait_within(PATIENCE, "the helper and the command to start", || {
        let turn = resume(&mut watcher, thread)["turns"][0].clone();
        turn["subagents"][0]["state"] == "working" && turn["acts"].to_string().contains("sleep")
    });
    drop(model);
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
    } else {
        assert_eq!(ended["failure"]["cause"], "unreachable", "{events:?}");
        let again = json!({"op":"send","thread":thread,"text":"","retry":{"turn":1,"repeat":true}});
        assert_eq!(call(&mut peer, again)["turn"], 2);
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_that_loses_its_model_ends_its_helper_too_and_can_try_again() {
    real_codex_with_a_helper(&json!({"cmd":"sleep 60","yield_time_ms":3000}), false);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, the Codex release the install recipe names"]
fn real_codex_answers_though_its_helper_lost_the_network_meanwhile() {
    real_codex_with_a_helper(&json!({"cmd":"sleep 28","yield_time_ms":30000}), true);
}

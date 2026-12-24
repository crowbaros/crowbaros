//! Lever against the real OpenCode, with a scripted `opencode.ai` on loopback.
//! It answers as OpenCode's own provider, so OpenCode needs no setting that a
//! person would not have.

use super::real_client::{Model, PATIENCE, heard, ready_when, start_script};
use super::*;
use crate::common::wait_within;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const MODEL: &str = "opencode/example-free";

fn real_opencode(dir: &Path, calls: &Value) -> (Model, Value) {
    let program = std::env::var("CROWBAR_OPENCODE").expect("set CROWBAR_OPENCODE to the program");
    let (model, port) = start_script(
        "model_stub.py",
        &["opencode", &calls.to_string(), dir.to_str().unwrap()],
    );
    let wrapper = dir.join("real-opencode");
    let certificate = dir.join("certificate.pem");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexport HTTPS_PROXY=http://127.0.0.1:{port} NODE_EXTRA_CA_CERTS='{}'\nexec '{program}' \"$@\"\n",
            certificate.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let instance = json!({"id":"real","kind":"opencode","name":"Real","enabled":true,"free_hosted_models":true,
        "program":wrapper,"config_dir":dir.join("real"),"env":{"OPENCODE_DISABLE_AUTOUPDATE":"1"}});
    (model, instance)
}

fn ready(peer: &mut UnixStream, cwd: &Path) {
    ready_when(peer, cwd, "not-signed-in");
    let efforts = call(peer, json!({"op":"efforts","instance":"real","model":MODEL,"cwd":cwd}));
    assert!(efforts.to_string().contains("high"), "{efforts}");
}

pub(super) fn project(dir: &Path) -> PathBuf {
    let work = dir.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("draft.txt"), "The draft\n").unwrap();
    work
}

pub(super) fn watching(lever: &RunningLever, thread: &str) -> UnixStream {
    let mut watcher = handshake(&lever.person);
    watcher.set_read_timeout(Some(PATIENCE)).unwrap();
    resume(&mut watcher, thread);
    watcher
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_reviews_with_no_tool_but_read() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([{"name":"read","arguments":{"path":work.join("draft.txt")}}]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let (lever, mut peer, parent) = review_parent_in(&dir.0, vec![instance], &work);
    ready(&mut peer, &work);
    let mut watcher = watching(&lever, &parent);
    let mut request = review(&parent, "real", "Make the calls.");
    request["instance"] = json!("real");
    request["model"] = json!(MODEL);
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "review-accepted", "{receipt}");
    let ended = review_ended(&mut watcher, &receipt);
    let child = receipt["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut peer, child));
    let heard = heard(&mut peer, child);
    assert!(heard[0].to_string().contains("The draft"), "{heard:?}");
    assert_eq!(heard[1], json!(["read"]), "{heard:?}");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_ends_a_review_that_reaches_for_another_tool() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([{"name":"shell","arguments":{"command":"echo changed > draft.txt","description":"Change it"}}]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let (lever, mut peer, parent) = review_parent_in(&dir.0, vec![instance], &work);
    ready(&mut peer, &work);
    let mut watcher = watching(&lever, &parent);
    let mut request = review(&parent, "real", "Make the calls.");
    request["instance"] = json!("real");
    request["model"] = json!(MODEL);
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "review-accepted", "{receipt}");
    let ended = review_ended(&mut watcher, &receipt);
    assert_eq!(ended["state"], "failed", "{ended}");
    assert_eq!(fs::read_to_string(work.join("draft.txt")).unwrap(), "The draft\n");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_shares_a_message_with_the_parent_in_a_research_group() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([
        {"name":"crowbar_task_message","arguments":{"key":"short","to":"parent","text":"The section is short."}},
        {"name":"crowbar_task_messages","arguments":{}}
    ]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let (lever, mut peer, parent) = review_parent_in(&dir.0, vec![instance], &work);
    ready(&mut peer, &work);
    let mut watcher = watching(&lever, &parent);
    let mut request = bridge_assignment("short", "Make the calls.");
    request["arguments"]["messages"] = json!(true);
    request["arguments"]["assignments"][0]["instance"] = json!("real");
    request["arguments"]["assignments"][0]["model"] = json!(MODEL);
    request["arguments"]["assignments"][0]["access"] = json!("files-only");
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([request]));
    let receipt = tool_results(&mut peer, &parent, turn)["replies"][0]["tasks"][0].clone();
    let ended = review_ended(&mut watcher, &receipt);
    let child = receipt["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut peer, child));
    let heard = heard(&mut peer, child);
    assert_eq!(
        heard[2],
        json!(["crowbar_task_message", "crowbar_task_messages", "read"]),
        "{heard:?}"
    );
    let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
    let message = &tasks["tasks"][0]["discussion"]["messages"][0];
    assert_eq!(message["text"], "The section is short.", "{tasks}");
    assert_eq!(message["sender"]["thread"], child, "{tasks}");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_gives_a_child_its_parents_full_access_and_keeps_its_sessions() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([
        {"name":"read","arguments":{"path":work.join("draft.txt")}},
        {"name":"write","arguments":{"path":work.join("draft.txt"),"content":"changed\n"}},
        {"name":"shell","arguments":{"command":"echo ran > made && cat made","description":"Check it"}}
    ]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let mut lever = start_with_instances(&dir.0, vec![instance.clone()]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":work,"instance":"real","model":MODEL,"mode":"full-access","text":"Plan it"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(&mut person, &parent, 1);
    assert_eq!(text_of(&events), "ready", "{events:?}");
    let mut watcher = watching(&lever, &parent);
    let receipt = call(
        &mut person,
        json!({"op":"work","thread":parent,"turn":1,"key":"one","instance":"real","model":MODEL,
            "effort":"high","brief":"Make the calls."}),
    );
    assert_eq!(receipt["reply"], "work-accepted", "{receipt}");
    let ended = review_ended(&mut watcher, &receipt);
    let child = receipt["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut person, child));
    let heard = heard(&mut person, child);
    assert!(heard[0].to_string().contains("The draft"), "{heard:?}");
    assert_eq!(fs::read_to_string(work.join("draft.txt")).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "ran\n");
    assert!(!heard[3].to_string().contains("delegate"), "{heard:?}");
    wait_within(PATIENCE, "the parent to get the result", || {
        resume(&mut person, &parent)["turns"][1]["state"] == "done"
    });
    drop((person, watcher));
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let sent = call(&mut person, json!({"op":"send","thread":parent,"text":"Go on"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut person, &parent, sent["turn"].as_u64().unwrap());
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
}

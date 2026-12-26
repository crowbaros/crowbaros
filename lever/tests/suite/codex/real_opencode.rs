//! Lever against the real OpenCode, with a scripted `opencode.ai` on loopback.
//! It answers as OpenCode's own provider, so OpenCode needs no setting that a
//! person would not have.

use super::real_client::{
    Model, PATIENCE, a_delegate_in_a_copy, an_order_under_a_delegate, heard, hidden_setting, parts_in_order,
    ready_when, shares_a_message, start_script, three_levels,
};
use super::*;
use crate::common::wait_within;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

pub(super) const MODEL: &str = "opencode/example-free";
const OFFERED: [&str; 7] = [
    "crowbar_cancel_task",
    "crowbar_delegate",
    "crowbar_delegate_targets",
    "crowbar_task_message",
    "crowbar_task_messages",
    "crowbar_task_result",
    "read",
];

pub(super) fn real_opencode(dir: &Path, calls: &Value) -> (Model, Value) {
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
fn real_opencode_limited_delegate_has_no_tool_but_read_and_the_task_tools() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([{"name":"read","arguments":{"path":work.join("draft.txt")}}]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &work);
    ready(&mut peer, &work);
    let mut watcher = watching(&lever, &parent);
    let mut request = limited_task(&parent, "real", "Make the calls.");
    request["assignments"][0]["instance"] = json!("real");
    request["assignments"][0]["model"] = json!(MODEL);
    request["assignments"][0]["access"] = json!("files-only");
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut peer, child));
    let heard = heard(&mut peer, child);
    assert!(heard[0].to_string().contains("The draft"), "{heard:?}");
    assert_eq!(heard[1], json!(OFFERED), "{heard:?}");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_delegate_that_only_reads_gives_work_on_and_gets_its_result() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([
        {"name":"crowbar_delegate_targets","arguments":{"instance":"real"}},
        {"name":"crowbar_delegate","arguments":{"key":"part","assignments":[
            {"instance":"real","model":MODEL,"effort":"high","brief":"Read the draft."}]}}
    ]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &work);
    ready(&mut peer, &work);
    let mut watcher = watching(&lever, &parent);
    let mut request = limited_task(&parent, "real", "Make the calls.");
    request["assignments"][0]["instance"] = json!("real");
    request["assignments"][0]["model"] = json!(MODEL);
    request["assignments"][0]["access"] = json!("files-only");
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    let reader = receipt["tasks"][0]["child"].as_str().unwrap();
    let record = resume(&mut peer, reader);
    assert_eq!(ended["state"], "done", "{ended} {record}");
    assert_eq!(ended["child"]["turn"], 2, "{ended} {record}");
    let heard = heard(&mut peer, reader);
    assert_eq!(heard[1]["tasks"][0]["access"], "files-only", "{heard:?}");
    let report = record["turns"][1]["message"].as_str().unwrap();
    assert!(report.contains("ready"), "{report}");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_gives_work_down_three_levels_with_the_access_of_the_first() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([
        {"name":"shell","arguments":{"command":"echo ran >> made","description":"Check it"}},
        {"name":"crowbar_delegate","arguments":{"key":"on","assignments":[
            {"instance":"real","model":MODEL,"effort":"high","brief":"Make the calls.","access":"parent"}]}}
    ]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let heard = three_levels(&lever, &mut person, &work, MODEL, "full-access", "Make the calls.");
    for (level, given) in [(0, true), (1, true), (2, false)] {
        assert_eq!(heard[level][1]["reply"] == "delegated", given, "{heard:?}");
        let offered = heard[level][2].as_array().unwrap();
        assert_eq!(offered.contains(&json!("crowbar_delegate")), given, "{offered:?}");
        assert!(!offered.contains(&json!("crowbar_launch_thread")), "{offered:?}");
    }
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "ran\nran\nran\n");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_as_a_delegate_gives_an_order_and_one_answer_goes_up() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([
        {"name":"shell","arguments":{"command":"echo ran >> made","description":"Check it"}},
        {"name":"crowbar_delegate","arguments":parts_in_order(MODEL, "Make the calls.")}
    ]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let heard = an_order_under_a_delegate(&lever, &mut person, &work, MODEL, "full-access", "Make the calls.");
    for (index, heard) in heard.iter().enumerate() {
        assert_eq!(heard[1]["reply"] == "delegated", index == 0, "{heard:?}");
    }
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "ran\n".repeat(4));
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_ends_a_limited_delegate_that_reaches_for_another_tool() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([{"name":"shell","arguments":{"command":"echo changed > draft.txt","description":"Change it"}}]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &work);
    ready(&mut peer, &work);
    let mut watcher = watching(&lever, &parent);
    let mut request = limited_task(&parent, "real", "Make the calls.");
    request["assignments"][0]["instance"] = json!("real");
    request["assignments"][0]["model"] = json!(MODEL);
    request["assignments"][0]["access"] = json!("files-only");
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    assert_eq!(ended["state"], "failed", "{ended}");
    assert_eq!(fs::read_to_string(work.join("draft.txt")).unwrap(), "The draft\n");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_shares_a_message_with_the_parent_whatever_its_access() {
    for access in ["parent", "files-only"] {
        let dir = TempDir::new();
        let work = project(&dir.0);
        let calls = json!([
            {"name":"crowbar_task_message","arguments":{"key":"short","to":"parent","text":"The section is short."}},
            {"name":"crowbar_task_messages","arguments":{}}
        ]);
        let (_model, instance) = real_opencode(&dir.0, &calls);
        let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &work);
        ready(&mut peer, &work);
        let assignment =
            json!({"instance":"real","model":MODEL,"effort":"high","brief":"Make the calls.","access":access});
        let heard = shares_a_message(&lever, &mut peer, &dir.0, &parent, &assignment);
        if access == "files-only" {
            assert_eq!(heard[2], json!(OFFERED), "{heard:?}");
        }
    }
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
        json!({"op":"delegate","thread":parent,"turn":1,"key":"one","assignments":[
            {"instance":"real","model":MODEL,"effort":"high","brief":"Make the calls.","access":"parent"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut person, child));
    let heard = heard(&mut person, child);
    assert!(heard[0].to_string().contains("The draft"), "{heard:?}");
    assert_eq!(fs::read_to_string(work.join("draft.txt")).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "ran\n");
    let offered = heard[3].as_array().unwrap();
    for (tool, given) in [
        ("crowbar_delegate", true),
        ("crowbar_task_result", true),
        ("crowbar_launch_thread", false),
    ] {
        assert_eq!(offered.contains(&json!(tool)), given, "{tool}: {offered:?}");
    }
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

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_follows_the_projects_ignored_settings_in_its_own_copy() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let rules = json!({"permission":{"bash":{"touch *":"deny"}}});
    hidden_setting(&work, "opencode.json", &rules);
    let run = |command: &str| json!({"name":"shell","arguments":{"command":command,"description":"Check it"}});
    let calls = json!([run("echo ran > made && cat made"), run("touch denied")]);
    let (_model, instance) = real_opencode(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let (copy, heard) = a_delegate_in_a_copy(&lever, &mut person, &work, MODEL);
    assert!(copy.join("opencode.json").exists());
    assert_eq!(fs::read_to_string(copy.join("made")).unwrap(), "ran\n", "{heard:?}");
    assert!(!copy.join("denied").exists(), "{heard:?}");
    assert!(!work.join("made").exists() && !work.join("denied").exists());
}

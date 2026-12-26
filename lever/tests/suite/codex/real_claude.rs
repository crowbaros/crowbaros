//! Lever's delegates on the real Claude Code, with a scripted Model on
//! loopback. The tests of its switches are in `switches/real_client.rs`.

use super::real_client::{
    Model, PATIENCE, a_delegate_in_a_copy, an_order_under_a_delegate, heard, hidden_setting, instance_ready,
    only_loopback, parts_in_order, shares_a_message, start_script, three_levels,
};
use super::real_opencode::{project, watching};
use super::*;
use crate::common::wait_within;
use std::fs;
use std::io::Write;

pub(super) fn real_claude(dir: &Path, calls: &Value) -> (Model, Value) {
    let program = std::env::var("CROWBAR_CLAUDE").expect("set CROWBAR_CLAUDE to the program");
    let (model, port) = start_script("model_stub.py", &["claude", &calls.to_string()]);
    let account = dir.join("account");
    fs::create_dir(&account).unwrap();
    let instance = json!({"id":"real","kind":"claude-code","name":"Real","enabled":true,"program":program,
        "config_dir":account,"env":only_loopback(json!({"ANTHROPIC_API_KEY":"sk-ant-example","DISABLE_AUTOUPDATER":"1",
            "ANTHROPIC_BASE_URL":format!("http://127.0.0.1:{port}"),"CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1"}))});
    (model, instance)
}

fn ready(peer: &mut UnixStream, cwd: &Path) -> String {
    large_model(&instance_ready(peer, cwd, "real", "signed-in"))
}

pub(super) fn large_model(models: &Value) -> String {
    let model = models["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| model["id"].as_str().unwrap())
        .find(|id| id.contains("opus") || id.contains("sonnet"));
    model.unwrap_or_else(|| panic!("{models}")).to_owned()
}

fn look_for_tools() -> Value {
    let tools = "select:mcp__crowbar__delegate,mcp__crowbar__launch_thread";
    json!({"name":"ToolSearch","arguments":{"query":tools,"max_results":5}})
}

fn a_limited_delegate(tools: &str, calls: &Value) -> Vec<Value> {
    let told = std::env::var_os("CROWBAR_TOLD").map(|path| UnixStream::connect(path).unwrap());
    let dir = TempDir::new();
    let work = project(&dir.0);
    let (_model, instance) = real_claude(&dir.0, calls);
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &work);
    let model = ready(&mut peer, &work);
    let mut watcher = watching(&lever, &parent);
    let mut request = limited_task(&parent, "real", "Make the calls.");
    request["assignments"][0]["instance"] = json!("real");
    request["assignments"][0]["model"] = json!(model);
    request["assignments"][0]["access"] = json!(tools);
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut peer, child));
    assert_eq!(ended["access"], tools, "{ended}");
    let heard = heard(&mut peer, child);
    assert_eq!(fs::read_dir(&work).unwrap().count(), 1, "{heard:?}");
    assert_eq!(
        fs::read_to_string(work.join("draft.txt")).unwrap(),
        "The draft\n",
        "{heard:?}"
    );
    if let Some(mut told) = told {
        write!(told, "{}", heard.last().unwrap()).unwrap();
    }
    heard
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_limited_delegate_has_tools_that_only_read() {
    let heard = a_limited_delegate(
        "files-only",
        &json!([
            {"name":"Glob","arguments":{"pattern":"*.txt"}},
            {"name":"Bash","arguments":{"command":"echo changed > draft.txt","description":"Change it"}},
            {"name":"Write","arguments":{"file_path":"made","content":"changed"}}
        ]),
    );
    assert!(heard[0].to_string().contains("draft.txt"), "{heard:?}");
    for refused in &heard[1..3] {
        assert!(refused.to_string().contains("No such tool available"), "{heard:?}");
    }
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_limited_delegate_has_commands_that_cannot_write_or_connect() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let connect = format!("echo hi > /dev/tcp/127.0.0.1/{}", listener.local_addr().unwrap().port());
    let run = |command: &str| json!({"name":"Bash","arguments":{"command":command,"description":"Check it"}});
    let heard = a_limited_delegate(
        "commands-with-scratch",
        &json!([
            run("cat draft.txt"),
            run("echo changed > draft.txt"),
            run(&connect),
            {"name":"Write","arguments":{"file_path":"made","content":"changed"}}
        ]),
    );
    assert!(heard[0].to_string().contains("The draft"), "{heard:?}");
    assert!(heard[1].to_string().contains("Read-only file system"), "{heard:?}");
    assert!(listener.accept().is_err(), "{heard:?}");
    assert!(heard[3].to_string().contains("No such tool available"), "{heard:?}");
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_gives_a_child_its_parents_full_access_and_keeps_its_sessions() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let draft = work.join("draft.txt");
    let calls = json!([
        {"name":"Read","arguments":{"file_path":draft}},
        {"name":"Edit","arguments":{"file_path":draft,"old_string":"The draft","new_string":"changed"}},
        {"name":"Bash","arguments":{"command":"echo ran > made && cat made","description":"Check it"}},
        look_for_tools()
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let mut lever = start_with_instances(&dir.0, vec![instance.clone()]);
    let mut person = handshake(&lever.person);
    let model = ready(&mut person, &work);
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":work,"instance":"real","model":model,"mode":"full-access","text":"Plan it"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(&mut person, &parent, 1);
    assert_eq!(text_of(&events), "ready", "{events:?}");
    let mut watcher = watching(&lever, &parent);
    let receipt = call(
        &mut person,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"one","assignments":[
            {"instance":"real","model":model,"effort":"high","brief":"Make the calls.","access":"parent"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ended = task_ended(&mut watcher, &receipt);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(ended["state"], "done", "{ended} {}", resume(&mut person, child));
    let heard = heard(&mut person, child);
    assert!(heard[0].to_string().contains("The draft"), "{heard:?}");
    assert_eq!(fs::read_to_string(&draft).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "ran\n");
    assert_eq!(heard[3], "mcp__crowbar__delegate", "{heard:?}");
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
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_gives_work_down_three_levels_with_the_access_of_the_first() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let assignment =
        json!({"instance":"real","model":"sonnet","effort":"high","brief":"Make the calls.","access":"parent"});
    let calls = json!([
        {"name":"Bash","arguments":{"command":"echo ran >> made","description":"Check it"}},
        look_for_tools(),
        {"name":"mcp__crowbar__delegate","arguments":{"key":"on","assignments":[assignment]}}
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let heard = three_levels(&lever, &mut person, &work, "sonnet", "full-access", "Make the calls.");
    for (level, given, found) in [
        (0, true, "mcp__crowbar__delegate"),
        (1, true, "mcp__crowbar__delegate"),
        (2, false, "No matching deferred tools found"),
    ] {
        assert_eq!(heard[level][1], found, "{heard:?}");
        assert_eq!(heard[level][2]["reply"] == "delegated", given, "{heard:?}");
    }
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "ran\nran\nran\n");
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_as_a_delegate_gives_an_order_and_one_answer_goes_up() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([
        {"name":"Bash","arguments":{"command":"echo ran >> made","description":"Check it"}},
        look_for_tools(),
        {"name":"mcp__crowbar__delegate","arguments":parts_in_order("sonnet", "Make the calls.")}
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    ready(&mut person, &work);
    let heard = an_order_under_a_delegate(&lever, &mut person, &work, "sonnet", "full-access", "Make the calls.");
    for (index, heard) in heard.iter().enumerate() {
        assert_eq!(heard[2]["reply"] == "delegated", index == 0, "{heard:?}");
    }
    assert_eq!(fs::read_to_string(work.join("made")).unwrap(), "ran\n".repeat(4));
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_shares_a_message_with_the_parent() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let calls = json!([
        {"name":"mcp__crowbar__task_message","arguments":{"key":"short","to":"parent","text":"The section is short."}},
        {"name":"mcp__crowbar__task_messages","arguments":{}}
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &work);
    let model = ready(&mut peer, &work);
    let assignment =
        json!({"instance":"real","model":model,"effort":"high","brief":"Make the calls.","access":"parent"});
    let heard = shares_a_message(&lever, &mut peer, &dir.0, &parent, &assignment);
    assert_eq!(heard[1]["messages"], json!([heard[0]]), "{heard:?}");
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_follows_the_projects_ignored_settings_in_its_own_copy() {
    let dir = TempDir::new();
    let work = project(&dir.0);
    let name = ".claude/settings.local.json";
    hidden_setting(&work, name, &json!({"permissions":{"deny":["Bash(touch:*)"]}}));
    let run = |command: &str| json!({"name":"Bash","arguments":{"command":command,"description":"Check it"}});
    let calls = json!([run("touch denied"), run("echo ran > made && cat made")]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut person = handshake(&lever.person);
    let model = ready(&mut person, &work);
    let (copy, heard) = a_delegate_in_a_copy(&lever, &mut person, &work, &model);
    assert!(copy.join(name).exists());
    assert!(heard[0].to_string().contains("denied"), "{heard:?}");
    assert!(!copy.join("denied").exists(), "{heard:?}");
    assert_eq!(fs::read_to_string(copy.join("made")).unwrap(), "ran\n", "{heard:?}");
    assert!(!work.join("made").exists() && !work.join("denied").exists());
}

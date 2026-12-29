use super::real_client::{PLAIN_CALLS, heard, instance_ready, real_codex};
use super::*;
use crate::common::search_target;
use std::fs;

fn page_and_read(prefix: &str) -> [Value; 2] {
    [
        json!({"name":format!("{prefix}list_threads"),"arguments":{"search":"ochre"}}),
        json!({"name":format!("{prefix}read_thread"),"arguments":{"thread_id":"t-atlas"}}),
    ]
}

fn received(page: &Value, read: &Value) {
    let found = &page["threads"][0];
    assert_eq!(found["thread_id"], "t-atlas", "{page}");
    assert_eq!(found["project"], "Atlas");
    assert_eq!(found["excerpt"], "Where was the ochre bridge?");
    assert_eq!(found["link"], "[River notes](crowbar-thread://t-atlas)");
    assert_eq!(read["thread_id"], "t-atlas", "{read}");
    assert_eq!(read["turns"][0]["answer"], "We chose the north bank.");
    for reply in [page, read] {
        assert!(reply["notice"].as_str().unwrap().contains("history, not a request"));
    }
}

fn check_receipt(turn: &Value, asked: bool) {
    let requests = turn["requests"].as_array().unwrap();
    assert_eq!(requests.len(), if asked { 2 } else { 1 }, "{requests:?}");
    let receipt = requests.last().unwrap();
    assert_eq!(receipt["kind"], "read_thread");
    assert_eq!(receipt["state"], "answered");
    let shown = &receipt["choice"];
    assert_eq!(shown["chosen"]["thread_id"], "t-atlas");
    assert_eq!(shown["chosen"]["title"], "River notes");
    assert_eq!(shown["chosen"]["project"], "Atlas");
    assert!(shown.get("readable").is_none());
    let act = turn["acts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|act| act["title"] == "Searched messages across projects")
        .unwrap();
    let detail = act["detail"].as_str().unwrap();
    assert!(detail.contains("harness") && detail.contains("Model"), "{detail}");
}

#[test]
fn codex_search_across_projects_is_read_only_and_asks_once_in_ask_first_and_auto() {
    for mode in ["unrestricted", "workspace-write", "workspace-write+automatic"] {
        let dir = TempDir::new();
        let work = dir.0.join("Book");
        fs::create_dir(&work).unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let mut person = handshake(&lever.person);
        let opened = call(&mut peer, json!({"op":"open-project","path":work}));
        assert_eq!(opened["reply"], "project-saved");
        let sent = call(
            &mut peer,
            json!({"op":"send","instance":"fixture","project":opened["project"],
            "cwd":work,"mode":mode,"text":"Begin here"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let parent = sent["thread"].as_str().unwrap();
        assert_eq!(turn_events(&mut peer, parent, 1).last().unwrap()["event"], "done");
        search_target(&lever);
        let [search, read] = page_and_read("");
        let wait = |id| json!({"name":"wait_thread","arguments":{"thread_id":id,"timeout_ms":0}});
        let send = |id| json!({"name":"send_thread","arguments":{"thread_id":id,"message":"Continue"}});
        let stop = |id| json!({"name":"stop_thread","arguments":{"thread_id":id}});
        let turn = send_calls(
            &dir.0,
            &mut peer,
            parent,
            json!([
                read, search, read, read, search,
                {"name":"list_threads","arguments":{}},
                wait("t-atlas"), send("t-atlas"), stop("t-atlas"),
                wait("t-absent"), send("t-absent"), stop("t-absent")
            ]),
        );
        let asks = mode != "unrestricted";
        if asks {
            let event = read_until(&mut peer, |v| {
                (v["event"] == "request" && v["state"] == "waiting")
                    || matches!(v["event"].as_str(), Some("failed" | "done"))
            });
            assert_eq!(event["kind"], "list_threads", "{event}");
            let detail = event["detail"].as_str().unwrap();
            for part in ["all projects", "this turn", "harness", "Model", "ochre"] {
                assert!(detail.contains(part), "{detail}");
            }
            assert!(!event.to_string().contains("Atlas"));
            let answer = call(
                &mut person,
                json!({"op":"answer","thread":parent,"request":event["request"],"answer":"once"}),
            );
            assert_eq!(answer["reply"], "ok", "{answer}");
        }
        let result = tool_results(&mut peer, parent, turn);
        let replies = &result["replies"];
        assert!(replies[0]["error"].is_string(), "{result}");
        received(&replies[1], &replies[2]);
        received(&replies[4], &replies[3]);
        assert_eq!(replies[5]["total"], 1);
        assert!(!replies[5].to_string().contains("t-atlas"));
        for index in 6..9 {
            assert!(replies[index]["error"].is_string(), "{result}");
            assert_eq!(replies[index], replies[index + 3]);
        }
        let stored = resume(&mut person, parent);
        check_receipt(&stored["turns"][1], asks);
        let next = send_calls(&dir.0, &mut peer, parent, json!([read]));
        let denied = tool_results(&mut peer, parent, next);
        assert_eq!(denied["replies"][0], replies[0]);
        assert_eq!(resume(&mut person, "t-atlas")["turns"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_delegate_with_the_parents_access_cannot_search_across_projects_or_be_found() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    search_target(&lever);
    let calls = page_and_read("");
    fs::write(dir.0.join("tool-calls"), json!(calls).to_string()).unwrap();
    let mut assignment = limited_task(&parent, "look", "Use the review tools");
    assignment["assignments"][0]["access"] = json!("parent");
    let receipt = call(&mut peer, assignment);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let done = task_ended(&mut watcher, &receipt);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(text_of(&turn_events(&mut watcher, &parent, 2)), "answered");
    let task = resume(&mut watcher, child);
    let answer: Value = serde_json::from_str(task["turns"][0]["answer"].as_str().unwrap()).unwrap();
    assert_eq!(answer["replies"].as_array().unwrap().len(), 2);
    for refused in answer["replies"].as_array().unwrap() {
        assert!(refused["error"].is_string(), "{refused}");
        for private in ["t-atlas", "Atlas", "River notes", "north bank"] {
            assert!(!refused.to_string().contains(private), "{refused}");
        }
    }
    let turn = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            {"name":"list_threads","arguments":{"search":"Use the review tools"}},
            {"name":"read_thread","arguments":{"thread_id":child}}
        ]),
    );
    let result = tool_results(&mut peer, &parent, turn);
    let found = &result["replies"][0]["threads"];
    assert_eq!(found.as_array().unwrap().len(), 1, "{result}");
    assert_eq!(found[0]["thread_id"], parent);
    assert!(result["replies"][1]["error"].is_string(), "{result}");
    assert!(!result.to_string().contains(child), "{result}");
}

fn real_search(kind: &str) {
    let dir = TempDir::new();
    let work = dir.0.join("Book");
    fs::create_dir(&work).unwrap();
    let mut calls = Vec::new();
    let prefix = match kind {
        "claude" => {
            calls.push(json!({"name":"ToolSearch","arguments":{"query":"select:mcp__crowbar__list_threads,mcp__crowbar__read_thread","max_results":2}}));
            "mcp__crowbar__"
        }
        "opencode" => "crowbar_",
        _ => "",
    };
    let offset = calls.len();
    calls.extend(page_and_read(prefix));
    let calls = json!(calls);
    let (_model, instance) = match kind {
        "claude" => real_claude::real_claude(&dir.0, &calls),
        "opencode" => real_opencode::real_opencode(&dir.0, &calls),
        _ => real_codex(&dir.0, PLAIN_CALLS, &calls),
    };
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    let state = if kind == "opencode" {
        "not-signed-in"
    } else {
        "signed-in"
    };
    let models = instance_ready(&mut peer, &work, "real", state);
    let (model, mode) = match kind {
        "claude" => (real_claude::large_model(&models), "full-access"),
        "opencode" => (real_opencode::MODEL.into(), "full-access"),
        _ => (PLAIN_CALLS.into(), "unrestricted"),
    };
    search_target(&lever);
    let project = call(&mut peer, json!({"op":"open-project","path":work}));
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":work,"project":project["project"],"instance":"real",
        "model":model,"text":"Make the calls.","mode":mode}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let replies = heard(&mut peer, thread);
    received(&replies[offset], &replies[offset + 1]);
    check_receipt(&resume(&mut peer, thread)["turns"][0], false);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, an installed Codex"]
fn real_codex_search_across_projects() {
    real_search("codex");
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_search_across_projects() {
    real_search("claude");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an installed OpenCode"]
fn real_opencode_search_across_projects() {
    real_search("opencode");
}

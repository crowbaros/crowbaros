use super::*;
use std::fs;

fn action(id: &str, tool: &str, arguments: Value) -> Value {
    json!({"step":"call_mcp","id":id,"server":"crowbar","tool":tool,"arguments":arguments})
}

fn update(id: &str) -> Value {
    action(
        id,
        "update_project",
        json!({"project":"work","scripts":[{"id":"pdf","name":"Build PDF","command":"printf draft > book","run_on_copy_create":true}]}),
    )
}

fn start(dir: &Path, steps: Value, mode: &str) -> (RunningLever, UnixStream, String, Value) {
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    let (lever, mut peer) = configured_parent(
        dir,
        json!({"version":"2.1.345","rules":[{"contains":"Project work","steps":steps}]}),
    );
    let project = call(&mut peer, json!({"op":"open-project","path":work}))["project"].clone();
    assert!(project.is_string());
    let other = dir.join("Private");
    fs::create_dir(&other).unwrap();
    assert_eq!(
        call(&mut peer, json!({"op":"open-project","path":other}))["reply"],
        "project-saved"
    );
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude-code","mode":mode,"project":project,"cwd":work,"text":"Project work"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    (lever, peer, sent["thread"].as_str().unwrap().into(), project)
}

fn calls(dir: &Path) -> Value {
    Value::Array(
        live_log_entries(&dir.join("log"))
            .into_iter()
            .filter(|v| v["event"] == "mcp")
            .map(|v| json!([v["id"], v["ok"]]))
            .collect(),
    )
}

fn project(peer: &mut UnixStream) -> Value {
    call(peer, json!({"op":"list-projects","search":"work"}))["projects"][0].clone()
}

#[test]
fn only_the_verified_main_call_can_prepare_actions_and_it_cannot_grant_trust_or_edit_another_project() {
    let dir = TempDir::new();
    let steps = json!([
        {"step":"subagent","task_id":"worker","tool_use_id":"worker-step","description":"Check","prompt":"Help","steps":[
            update("helper"),{"step":"text","text":"Checked"}
        ]},
        action("other","update_project",json!({"project":"Private","pinned":true})),
        action("trust","update_project",json!({"project":"work","trusted_setup":[]})),
        action("preferences","update_project",json!({"project":"work","defaults":{}})),
        update("main"), {"step":"text","text":"Prepared"}
    ]);
    let (_lever, mut peer, thread, id) = start(&dir.0, steps, "full-access");
    let events = turn_events(&mut peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(
        calls(&dir.0),
        json!([
            ["helper", false],
            ["other", false],
            ["trust", false],
            ["preferences", false],
            ["main", true]
        ]),
        "{events:?}"
    );
    let saved = project(&mut peer);
    assert_eq!(saved["id"], id);
    assert_eq!(saved["scripts"][0]["name"], "Build PDF");
    assert_eq!(saved["trusted_setup"], json!([]));
    assert!(!dir.0.join("work/book").exists());
    assert_eq!(
        call(&mut peer, json!({"op":"list-projects","pinned_only":true}))["projects"],
        json!([])
    );
}

#[test]
fn limited_modes_ask_for_the_whole_change_once_and_recheck_the_project_after_approval() {
    for (mode, answer, stale) in [
        ("plan", "no", false),
        ("auto", "no", false),
        ("accept-edits", "once", true),
        ("ask-first", "once", false),
    ] {
        let dir = TempDir::new();
        let (lever, mut peer, thread, id) =
            start(&dir.0, json!([update("save"),{"step":"text","text":"Finished"}]), mode);
        let mut person = handshake(&lever.person);
        let event = read_until(&mut peer, |e| {
            matches!(e["event"].as_str(), Some("request" | "done" | "failed"))
        });
        if mode == "plan" {
            assert_eq!(event["event"], "done", "{event}");
        } else {
            assert_eq!(event["title"], "Update this project?", "{mode}: {event}");
            let detail = event["detail"].as_str().unwrap();
            for want in [
                id.as_str().unwrap(),
                dir.0.join("work").to_str().unwrap(),
                "Build PDF",
                "printf draft > book",
                "Proposed for copy setup",
            ] {
                assert!(detail.contains(want), "{mode}: {detail}");
            }
            assert_eq!(project(&mut person)["scripts"], json!([]));
            if stale {
                assert_eq!(
                    call(&mut person, json!({"op":"update-project","project":id,"pinned":true}))["reply"],
                    "project-updated"
                );
            }
            let answered = call(
                &mut person,
                json!({"op":"answer","thread":thread,"request":event["request"],"answer":answer}),
            );
            assert_eq!(answered["reply"], "ok", "{answered}");
            let events = turn_events(&mut peer, &thread, 1);
            assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        }
        let saved = project(&mut person);
        let allowed = answer == "once" && !stale;
        assert_eq!(calls(&dir.0), json!([["save", allowed]]), "{mode}");
        assert_eq!(saved["scripts"].as_array().unwrap().len(), usize::from(allowed));
        assert_eq!(saved["pinned"], stale);
        assert!(!dir.0.join("work/book").exists());
    }
}

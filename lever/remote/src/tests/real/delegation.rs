// SPDX-License-Identifier: MIT

use super::*;

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_shows_a_wait_on_the_phone_and_ends_it_for_the_desktop_too() {
    let real = RealLever::start(|_| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [{"steps":[{"kind":"mcp_call","id":"c","tool":"set_wait","reply":"{mcp_result}",
                "arguments":{"on":"time","in_minutes":600,"note":"Read the report"}}]}]
        })
    });
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["delegation"]});
    real.phone.negotiate(offer);
    let mut desktop = real.desktop();
    assert_eq!(
        desktop.ask(&json!({"op":"waits","watch":true}))["waits"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let mut view = real.watch();
    assert_eq!(view.snapshot.waits, Some(vec![]));
    let id = real.send("Remind me");
    let prompt = view.until(|snapshot| {
        let waiting = snapshot.waits.iter().flatten().next().is_some();
        let thread = snapshot.threads.iter().find(|thread| thread.id == id)?;
        let asked = thread.pending.iter().find_map(|prompt| match prompt {
            wire::Prompt::Permission { id, .. } => Some(id.clone()),
            _ => None,
        });
        (waiting || asked.is_some()).then_some(asked)
    });
    if let Some(prompt) = prompt {
        let answer = json!({"type":"answer","thread":id,"prompt":prompt,"answer":"once","responses":{}});
        assert_eq!(real.phone.lever(answer)["type"], "ok");
    }
    let wait = view.until(|snapshot| snapshot.waits.iter().flatten().next().cloned());
    assert_eq!(
        (&wait.thread, wait.note.as_deref(), wait.on.as_str()),
        (&id, Some("Read the report"), "time")
    );
    let end = json!({"type":"end_wait","thread":id,"wait":wait.id});
    assert_eq!(real.phone.lever(end.clone())["type"], "ok");
    let ended = desktop.event(|event| event["event"] == "wait" && event["state"] == "ended");
    assert_eq!(ended["wait"]["wait"], wait.id);
    view.until(|snapshot| snapshot.waits.as_ref().filter(|waits| waits.is_empty()).cloned());
    assert_eq!(real.phone.lever(end)["message"], "This wait has ended.");
    let evidence = real.phone.lever(json!({"type":"task_evidence","thread":id}));
    assert_eq!(evidence["evidence"], Value::Null);
    assert_eq!(evidence["type"], "task_evidence", "{evidence}");
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_reports_a_delegate_that_works_on_after_its_parent_has_gone_idle() {
    let real = RealLever::start(|dir| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model","efforts":["high"]}],
            "turns": [
                {"match":"Look at the index","steps":[
                    {"kind":"await_file","path":dir.join("child")},
                    {"kind":"text","text":"Nothing is missing."}
                ]},
                {"match":"Give it out","steps":[{"kind":"await_file","path":dir.join("parent")}]},
                {"steps":[{"kind":"text","text":"Thanks."}]}
            ]
        })
    });
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["delegation"]});
    real.phone.negotiate(offer);
    let mut desktop = real.desktop();
    let mut view = real.watch();
    let mut events = real.phone.subscribe(None);
    events.snapshot();
    let sent = real.phone.lever(json!({"type":"send","text":"Give it out","target":{
        "type":"new","project":null,"instance":OPENCODE_INSTANCE_ID,"model":"m","effort":"high","mode":"full-access"}}));
    let id = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}")).to_owned();
    let working = |snapshot: &wire::Snapshot, id: &str| snapshot.threads.iter().any(|t| t.id == id && t.working);
    view.until(|snapshot| working(snapshot, &id).then_some(()));
    let targets = real.phone.lever(json!({"type":"delegate_targets","thread":id}));
    let target = &targets["targets"][0];
    assert_eq!(target["available"], true, "{targets}");
    let model = &target["models"][0];
    let given = desktop.ask(&json!({"op":"delegate","thread":id,"turn":1,"key":"one","assignments":[
        {"instance":target["instance"],"model":model["id"],"effort":model["efforts"][0],"brief":"Look at the index"}]}));
    let child = given["tasks"][0]["child"]
        .as_str()
        .unwrap_or_else(|| panic!("{given}"))
        .to_owned();
    fs::write(real.dir().join("parent"), "").unwrap();
    view.until(|snapshot| (working(snapshot, &child) && !working(snapshot, &id)).then_some(()));
    let parent = view
        .snapshot
        .threads
        .iter()
        .find(|t| t.id == child)
        .unwrap()
        .delegation
        .clone();
    assert_eq!(parent.unwrap().thread, id);
    let tasks = real.phone.lever(json!({"type":"tasks","thread":id,"before":null}));
    assert_eq!(tasks["tasks"][0]["state"], "working", "{tasks}");
    let mut watcher = real.desktop();
    watcher.ask(&json!({"op":"tasks","thread":id,"watch":true}));
    fs::write(real.dir().join("child"), "").unwrap();
    view.until(|snapshot| {
        let turn = snapshot.turns.iter().find(|turn| turn.thread == child)?;
        (turn.answer == "Nothing is missing.").then_some(())
    });
    let done = loop {
        if let Frame::Event {
            event: wire::Event::Task { thread, task },
            ..
        } = events.read()
            && task.ended.is_some()
        {
            assert_eq!(thread, id);
            break task;
        }
    };
    assert_eq!(done.state, wire::TaskState::Done);
    assert_eq!(done.child.unwrap().thread, child);
    let told = watcher.event(|event| event["event"] == "task" && event["task"]["state"] == "done");
    assert_eq!(told["task"]["id"], done.id);
    let evidence = real.phone.lever(json!({"type":"task_evidence","thread":child}));
    assert_eq!(evidence["evidence"]["task"], done.id, "{evidence}");
}

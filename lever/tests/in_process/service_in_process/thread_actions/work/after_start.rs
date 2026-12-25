use super::asking::{
    CHILDREN, FULL, READS, WORKSPACE, asks, assign, by_person, fleet, parent_on, parent_reports, receipt, request,
};
use super::groups::open_on;
use super::*;

const SURE: &str = "The person, the parent and its other children may be changing the same folder";

fn give_one(working: &mut Working, key: &str, assignment: &Value) -> String {
    let call = tool(
        &working.pair,
        "main",
        "delegate",
        request(key, std::slice::from_ref(assignment)),
    );
    let reply = working.pair.response(&call);
    let child = receipt(&reply)["tasks"][0]["child"].as_str().unwrap().to_owned();
    working.child.clone_from(&child);
    child
}

fn full_mode(instance: &str) -> &'static str {
    if instance == "codex" { "unrestricted" } else { FULL }
}

fn model(instance: &str) -> &'static str {
    CHILDREN
        .iter()
        .find(|(id, ..)| *id == instance)
        .map_or(MODEL, |(_, _, model)| model)
}

pub(super) fn evidence(working: &mut Working) -> Value {
    let query = json!({"op":"task-evidence","thread":working.child});
    let reply = person(&mut working.pair, &query);
    assert_eq!(reply["reply"], "task-evidence", "{reply}");
    reply["evidence"].clone()
}

pub(super) fn recheck(working: &mut Working) -> Value {
    let task = working.text(
        "SELECT id FROM tasks WHERE child_thread=?1 ORDER BY child_turn DESC LIMIT 1",
        &working.child,
    );
    let request = json!({"op":"recheck","thread":working.child,"task":task,"text":"Look at it once more"});
    person(&mut working.pair, &request)
}

fn commit(working: &Working, revision: &str) {
    let head = working.pair.project.join(".git/HEAD");
    std::fs::create_dir_all(head.parent().unwrap()).unwrap();
    std::fs::write(head, revision.repeat(20)).unwrap();
    std::fs::write(working.pair.project.join("chapter.md"), revision.repeat(3)).unwrap();
}

#[test]
fn a_council_member_is_compared_with_the_folder_and_rechecked_after_a_commit() {
    let pair = parent(FULL);
    let mut working = Working {
        parent: pair.caller.clone(),
        child: pair.caller.clone(),
        pair,
    };
    commit(&working, "1a");
    let assignment = give(&working.pair, "one", None)["arguments"]["assignments"][0].clone();
    let child = give_one(&mut working, "council", &assignment);
    assert!(working.open(1, FULL).unwrap().contains("<delegated-task>"));
    let early = recheck(&mut working);
    assert_eq!(early["code"], "working", "{early}");
    working.end(&child, 1);
    let first = evidence(&mut working);
    assert_eq!(first["assigned"]["source"]["revision"], "1a".repeat(20), "{first}");
    assert_eq!(first["assigned"]["source"]["folder_changed"], false, "{first}");
    assert!(first.get("latest").is_none(), "{first}");
    let mut turn = 1;
    for (revision, mode) in [("2b", FULL), ("3c", "ask-first")] {
        commit(&working, revision);
        if mode != FULL {
            working.pair.harness.take_calls();
            assert_eq!(working.choose_mode(&child, mode)["reply"], "mode-set");
        }
        assert_eq!(evidence(&mut working)["assigned"]["source"]["folder_changed"], true);
        turn += 1;
        let sent = recheck(&mut working);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let prompt = working.prompt(turn).unwrap();
        assert_eq!(prompt.trim(), "Look at it once more", "{prompt}");
        working.end(&child, turn);
        let after = evidence(&mut working);
        assert_eq!(after["latest"]["turn"], turn, "{after}");
        assert_eq!(after["latest"]["source"]["revision"], revision.repeat(20), "{after}");
        assert_eq!(after["latest"]["source"]["folder_changed"], false, "{after}");
        assert_eq!(after["latest"]["source"]["access"], mode, "{after}");
    }
}

#[test]
fn a_recheck_goes_through_the_same_check_as_a_brief() {
    for change in ["parent access", "folder", "delegation"] {
        let mut working = Working::new(FULL);
        let (parent, child) = (working.parent.clone(), working.child.clone());
        working.end(&child, 1);
        let sent = recheck(&mut working);
        assert_eq!(sent["reply"], "sent", "{sent}");
        match change {
            "parent access" => {
                let unknown = "UPDATE threads SET mode='configured' WHERE id=?1";
                working.pair.db.execute(unknown, [&parent]).unwrap();
            }
            "folder" => {
                let project = working.pair.project.clone();
                std::fs::rename(&project, project.with_extension("old")).unwrap();
                std::fs::create_dir(&project).unwrap();
            }
            _ => {
                let off = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fake"]}});
                let reply = working
                    .pair
                    .service
                    .handle_request(PERSON, true, false, &off, &mut working.pair.log)
                    .reply
                    .unwrap();
                assert_eq!(reply["reply"], "ok", "{reply}");
            }
        }
        assert_eq!(working.prompt(2), None, "{change}");
        assert_ne!(working.state(&child), "done", "{change}");
    }
}

fn edits(working: &mut Working, path: std::path::PathBuf) {
    working.pair.harness.push_event(HarnessEvent::FilesEdited {
        thread_id: working.child.clone(),
        paths: vec![path],
    });
    working.pair.service.on_harness_readable(&mut working.pair.log);
}

#[test]
fn a_child_that_changed_its_folder_or_left_its_parent_has_nothing_to_compare() {
    let mut working = Working::new(FULL);
    let child = working.child.clone();
    let project = working.pair.project.clone();
    edits(&mut working, project.with_extension("notes").join("check.py"));
    edits(&mut working, "../check.py".into());
    working.end(&child, 1);
    assert!(evidence(&mut working).is_object());
    let sent = recheck(&mut working);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(working.prompt(2).is_some());
    edits(&mut working, "chapter.md".into());
    working.end(&child, 2);
    assert!(evidence(&mut working).is_null());
    let refused = recheck(&mut working);
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("This thread, or one it gave work to, changed files"),
        "{refused}"
    );

    let mut working = Working::new(FULL);
    let child = working.child.clone();
    working.end(&child, 1);
    assert_eq!(working.promote()["reply"], "ok");
    assert!(evidence(&mut working).is_null());
    let refused = recheck(&mut working);
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("no parent to check"),
        "{refused}"
    );
    let sent = json!({"op":"send","thread":child,"text":"Go on"});
    assert_eq!(person(&mut working.pair, &sent)["reply"], "sent");
}

#[test]
fn the_drawer_reads_the_parent_and_the_evidence_of_a_task_by_their_own_names() {
    let mut working = Working::new(FULL);
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    for (op, field) in [("task-parent", "parent"), ("task-evidence", "evidence")] {
        let query = json!({"op":op,"thread":child});
        let reply = person(&mut working.pair, &query);
        assert_eq!(reply["reply"], op, "{reply}");
        assert_eq!(reply["thread"], child, "{reply}");
        assert!(reply[field].is_object(), "{reply}");
        if op == "task-parent" {
            assert_eq!(reply["parent"]["thread"], parent, "{reply}");
        }
        let elsewhere = working
            .pair
            .service
            .handle_request(PERSON, true, false, &query, &mut working.pair.log)
            .reply
            .unwrap();
        assert_eq!(elsewhere["code"], "unsupported", "{elsewhere}");
        let none = person(&mut working.pair, &json!({"op":op,"thread":parent}));
        assert_eq!(none["reply"], op, "{none}");
        assert!(none.get(field).is_none(), "{none}");
    }
}

#[test]
fn a_child_set_to_ask_never_stops_asking_because_its_parent_changed() {
    let mut working = parent_on(HarnessKind::Codex, WORKSPACE);
    let parent = working.parent.clone();
    let call = tool(&working.pair, "main", "delegate", request("one", &[assign("fake")]));
    let card = asked(&mut working.pair, &call);
    assert_eq!(working.pair.answer(&card, "once")["reply"], "ok");
    let child = accepted(&working.pair.next());
    working.child.clone_from(&child);
    open_on(&mut working, &child, "child", WORKSPACE, MODEL);
    assert!(working.prompt(1).is_some());
    working.end(&child, 1);
    parent_reports(&mut working, HarnessKind::Codex, "workspace-write+never");
    for _ in 0..3 {
        working.pair.service.on_wake(&mut working.pair.log);
    }
    assert_eq!(working.mode(), WORKSPACE);
    let sent = json!({"op":"send","thread":child,"text":"Go on"});
    let refusal = person(&mut working.pair, &sent);
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(
        refusal["message"].as_str().unwrap().contains("when they ask you"),
        "{refusal}"
    );
    let mut again = assign("fake");
    again["continue_child"] = json!(child);
    let call = tool(&working.pair, "main", "delegate", request("two", &[again]));
    refused(&working.pair.response(&call), "differ in when they ask the person");
    assert_eq!(working.mode(), WORKSPACE);
    assert_eq!(working.promote()["reply"], "ok");
    assert_eq!(working.mode(), "read-only");

    let mut again = parent_on(HarnessKind::Codex, WORKSPACE);
    let call = tool(&again.pair, "main", "delegate", request("one", &[assign("fake")]));
    let card = asked(&mut again.pair, &call);
    assert_eq!(again.pair.answer(&card, "once")["reply"], "ok");
    again.child = accepted(&again.pair.next());
    let child = again.child.clone();
    open_on(&mut again, &child, "child", WORKSPACE, MODEL);
    assert!(again.prompt(1).is_some());
    again.pair.harness.take_calls();
    parent_reports(&mut again, HarnessKind::Codex, "workspace-write+never");
    again.pair.service.on_wake(&mut again.pair.log);
    assert!(again.cancelled());
    assert_ne!(parent, child);
}

#[test]
fn a_brief_waits_while_its_parents_harness_starts_again() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let parent = working.parent.clone();
    let child = give_one(&mut working, "one", &assign("codex"));
    working.end(&parent, 1);
    let instance = json!({"id":"fake","name":"Fake","kind":"opencode","program":"fake-harness","args":["again"]});
    let changed = working
        .pair
        .service
        .handle_request(
            10,
            true,
            false,
            &json!({"op":"update-instance","instance":instance}),
            &mut working.pair.log,
        )
        .reply
        .unwrap();
    assert_eq!(changed["reply"], "instance", "{changed}");
    let sent = json!({"op":"send","thread":parent,"text":"Meanwhile, list the chapters."});
    let reply = person(&mut working.pair, &sent);
    assert_eq!(reply["reply"], "sent", "{reply}");
    open_on(&mut working, &child, "child", "unrestricted", model("codex"));
    let prompted = |working: &Working| {
        working
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if *thread_id == child))
    };
    for _ in 0..50 {
        working.pair.service.on_harness_readable(&mut working.pair.log);
        working.pair.service.on_wake(&mut working.pair.log);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!prompted(&working));
    assert_eq!(working.task(), "working");
    open_on(&mut working, &parent, "main", FULL, MODEL);
    assert!(working.prompt_in(&child, 1).is_some());
    assert_eq!(
        working.text("SELECT starts||'' FROM tasks WHERE child_thread=?1", &child),
        "1"
    );
}

#[test]
fn a_brief_waits_while_its_parent_moves_to_another_harness() {
    for instance in ["claude", "opencode", "antigravity"].repeat(2) {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let parent = working.parent.clone();
        let child = give_one(&mut working, "one", &assign("codex"));
        working.end(&parent, 1);
        let sent = json!({"op":"send","thread":parent,"text":"Meanwhile, list the chapters.",
            "instance":instance,"model":model(instance),"mode":FULL});
        let reply = person(&mut working.pair, &sent);
        assert_eq!(reply["reply"], "sent", "{reply}");
        open_on(&mut working, &child, "child", "unrestricted", model("codex"));
        offer_high(&working.pair, "moved");
        drive_harness_start(&mut working.pair.service, &mut working.pair.log, &parent);
        working.pair.harness.set_session_mode("moved", FULL);
        let mut catalog = one_model_catalog(model(instance));
        catalog.modes = vec![FULL.into()];
        let opened = [
            HarnessEvent::Initialized,
            HarnessEvent::SessionReady {
                thread_id: parent.clone(),
                session_id: "moved".into(),
                afresh: false,
                catalog: Some(catalog),
                current_model: Some(model(instance).into()),
            },
        ];
        for event in opened {
            working.pair.harness.buffer_events(&parent, [event]);
            working.pair.service.on_harness_readable(&mut working.pair.log);
        }
        assert!(working.prompt_in(&child, 1).is_some(), "{instance}");
        assert_eq!(
            working.text("SELECT harness_instance FROM threads WHERE id=?1", &parent),
            instance
        );
    }
}

#[test]
fn a_childs_new_mode_reaches_the_parents_row() {
    let mut working = Working::new(FULL);
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    let told = |working: &mut Working, request: Option<&Value>| {
        let mut events = match request {
            Some(request) => {
                working
                    .pair
                    .service
                    .handle_request(PERSON, false, false, request, &mut working.pair.log)
                    .broadcasts
            }
            None => Vec::new(),
        };
        for _ in 0..3 {
            events.extend(
                working
                    .pair
                    .service
                    .on_harness_readable(&mut working.pair.log)
                    .broadcasts,
            );
            events.extend(working.pair.service.on_wake(&mut working.pair.log).broadcasts);
        }
        events
            .into_iter()
            .filter(|event| event.message["event"] == "task" && event.thread_id == parent)
            .map(|event| event.message["task"]["mode"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    told(&mut working, None);
    working.reports(&parent, "main", "ask-first");
    assert_eq!(told(&mut working, None), ["ask-first"]);
    let choose = json!({"op":"set-mode","thread":child,"mode":"plan"});
    assert_eq!(told(&mut working, Some(&choose)), ["plan"]);
    assert!(told(&mut working, None).is_empty());
}

#[test]
fn a_message_to_any_attached_delegate_takes_one_of_its_parents_places() {
    let mut working = Working::new(FULL);
    let first = working.child.clone();
    working.end(&first, 1);
    for key in ["two", "three", "four"] {
        let call = give(&working.pair, key, None);
        accepted(&working.pair.response(&call));
    }
    let sent = json!({"op":"send","thread":first,"text":"Go on"});
    let full = person(&mut working.pair, &sent);
    assert_eq!(full["code"], "refused", "{full}");
    assert!(
        full["message"].as_str().unwrap().contains("three other delegates"),
        "{full}"
    );
    assert_eq!(working.promote()["reply"], "ok");
    assert_eq!(person(&mut working.pair, &sent)["reply"], "sent");
}

#[test]
fn work_that_never_left_lever_says_so_and_is_not_offered_again() {
    for prompted in [false, true] {
        let mut working = if prompted {
            Working::new(FULL)
        } else {
            let pair = parent(FULL);
            let mut working = Working {
                parent: pair.caller.clone(),
                child: pair.caller.clone(),
                pair,
            };
            let assignment = give(&working.pair, "one", None)["arguments"]["assignments"][0].clone();
            give_one(&mut working, "one", &assignment);
            working
        }
        .restart();
        let history = json!({"op":"tasks","thread":working.parent});
        let task = person(&mut working.pair, &history)["tasks"][0].clone();
        assert_eq!(task["state"], "interrupted", "{task}");
        assert_eq!(task["prompt_may_have_been_sent"], prompted, "{task}");
        let error = task["error"].as_str().unwrap();
        assert_eq!(error.contains("No work had started"), !prompted, "{task}");
        assert_eq!(task["recovery"]["state"], "held", "{task}");
    }
}

#[test]
fn every_delegate_is_told_its_limit_before_the_brief() {
    for (access, instances) in [
        (
            "parent",
            ["fake", "claude", "codex", "opencode", "antigravity", "acp"].as_slice(),
        ),
        ("files-only", ["claude", "opencode", "antigravity"].as_slice()),
        ("commands", ["codex"].as_slice()),
    ] {
        for instance in instances {
            let mut working = parent_on(HarnessKind::OpenCode, FULL);
            let child = give_one(&mut working, "one", &asks(instance, access));
            let mode = if access == "parent" { full_mode(instance) } else { READS };
            open_on(&mut working, &child, "child", mode, model(instance));
            let prompt = working.prompt(1).unwrap_or_else(|| panic!("{instance} {access}"));
            assert!(
                prompt.starts_with(&format!("Check with {instance}.\n<delegated-task>")),
                "{prompt}"
            );
            let told = match access {
                "parent" => "the parent’s access: files, commands, network",
                "files-only" => "You can’t run commands or change anything.",
                _ => "run commands that change nothing",
            };
            assert!(prompt.contains(told), "{instance}: {prompt}");
            assert!(prompt.contains(SURE), "{instance}: {prompt}");
            assert_eq!(
                prompt.contains("root approvals"),
                access == "parent",
                "{instance}: {prompt}"
            );
            assert!(prompt.contains("so put what you found in your answer"), "{prompt}");
            let saved = working.text("SELECT message FROM turns WHERE thread_id=?1", &child);
            assert_eq!(saved, format!("Check with {instance}."));
        }
    }
}

#[test]
fn a_parent_that_gets_less_access_stops_and_lowers_the_children_of_every_harness() {
    for kind in [
        HarnessKind::ClaudeCode,
        HarnessKind::Codex,
        HarnessKind::OpenCode,
        HarnessKind::Antigravity,
        HarnessKind::Acp,
    ] {
        let (full, less) = if kind == HarnessKind::Codex {
            ("unrestricted", WORKSPACE)
        } else {
            (FULL, "ask-first")
        };
        for instance in ["fake", "claude", "codex", "opencode", "antigravity", "acp"] {
            for idle in [false, true] {
                let mut working = parent_on(kind, full);
                let mut given = request("one", &[assign(instance)]);
                for (field, value) in [
                    ("op", json!("delegate")),
                    ("thread", json!(working.parent)),
                    ("turn", json!(1)),
                ] {
                    given[field] = value;
                }
                let given = by_person(&mut working.pair, &given);
                let child = given["tasks"][0]["child"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{given}"))
                    .to_owned();
                working.child.clone_from(&child);
                let mode = if instance == "fake" { full } else { full_mode(instance) };
                open_on(&mut working, &child, "child", mode, model(instance));
                assert!(working.prompt(1).is_some(), "{kind:?} {instance}");
                if idle {
                    working.end(&child, 1);
                }
                working.pair.harness.take_calls();
                parent_reports(&mut working, kind, less);
                working.pair.service.on_wake(&mut working.pair.log);
                assert_eq!(working.cancelled(), !idle, "{kind:?} {instance}");
                if !idle {
                    working.stopped(1);
                    assert_eq!(working.task(), "stopped", "{kind:?} {instance}");
                    continue;
                }
                let sent = json!({"op":"send","thread":child,"text":"Go on"});
                let reply = person(&mut working.pair, &sent);
                let same = instance == "fake" || instance_kind(instance) == kind && kind != HarnessKind::Acp;
                if same {
                    assert_eq!(reply["reply"], "sent", "{kind:?} {instance} {reply}");
                    assert_eq!(working.mode(), less, "{kind:?} {instance}");
                } else {
                    assert_eq!(reply["code"], "refused", "{kind:?} {instance} {reply}");
                    let why = reply["message"].as_str().unwrap();
                    assert!(why.contains("can’t compare this child’s access"), "{why}");
                }
            }
        }
    }
}

fn instance_kind(instance: &str) -> HarnessKind {
    match instance {
        "claude" => HarnessKind::ClaudeCode,
        "codex" => HarnessKind::Codex,
        "antigravity" => HarnessKind::Antigravity,
        "acp" => HarnessKind::Acp,
        _ => HarnessKind::OpenCode,
    }
}

#[test]
fn a_mixed_group_after_a_restart_offers_only_its_reader_again() {
    let pair = fleet(HarnessKind::OpenCode, FULL);
    let mut working = Working {
        parent: pair.caller.clone(),
        child: pair.caller.clone(),
        pair,
    };
    let members = [assign("codex"), asks("codex", "commands")];
    let call = tool(&working.pair, "main", "delegate", request("mixed", &members));
    let given = receipt(&working.pair.response(&call));
    let mut working = working.restart();
    let history = json!({"op":"tasks","thread":working.parent});
    let tasks = person(&mut working.pair, &history)["tasks"].clone();
    for (task, (access, state)) in tasks
        .as_array()
        .unwrap()
        .iter()
        .zip([("parent", "held"), ("commands", "unsent")])
    {
        assert_eq!(task["access"], access, "{tasks}");
        assert_eq!(task["recovery"]["state"], state, "{tasks}");
    }
    assert_eq!(given["tasks"].as_array().unwrap().len(), 2, "{given}");
}

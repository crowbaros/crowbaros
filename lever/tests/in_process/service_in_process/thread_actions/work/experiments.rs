use super::asking::{FULL, READS, WORKSPACE, by_person, parent_in_folder, parent_on, with};
use super::groups::open_on;
use super::*;

mod retries;

pub(super) fn install_copy_tools(pair: &mut Pair) {
    use std::os::unix::fs::PermissionsExt;
    let binary = pair._dir.0.join("crowbar");
    std::fs::write(
        &binary,
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/suite/codex/system_copy_action.py"
        )),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    pair.service.set_crowbar_bin_for_test(binary);
}

fn experiments(mut work: Working, count: usize) -> (Working, Vec<String>) {
    let parent = work.parent.clone();
    work.finishes(&parent, 1);
    let children = assign_experiments(&mut work, &parent, count);
    (work, children)
}

fn assign_experiments(work: &mut Working, parent: &str, count: usize) -> Vec<String> {
    install_copy_tools(&mut work.pair);
    let tasks = (0..count)
        .map(|index| {
            with(
                "codex",
                &json!({
                    "access":"parent","workspace":{"type":"system_copy"},"purpose":format!("Try setting {index}")
                }),
            )
        })
        .collect::<Vec<_>>();
    let given = by_person(
        &mut work.pair,
        &json!({
            "op":"delegate","thread":parent,"turn":1,"key":"test","assignments":tasks,"report":"group"
        }),
    );
    assert_eq!(given["reply"], "delegated", "{given}");
    given["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| {
            assert_eq!(task["system_copy"]["state"], "preparing", "{task}");
            task["child"].as_str().unwrap().to_owned()
        })
        .collect()
}

fn until(work: &mut Working, name: &str, done: impl Fn(&Working) -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !done(work) {
        assert!(Instant::now() < deadline, "{name}: {:?}", work.pair.harness.calls());
        work.pair.service.on_wake(&mut work.pair.log);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn after_probe(work: &mut Working, parent: &str, child: &str) -> Value {
    open_on(work, child, "first", READS, "gpt");
    until(work, "the isolation probe", |work| {
        work.text("SELECT system_copy->>'$.state' FROM tasks WHERE child_thread=?1", child) == "ready"
            || work.task_of(child) != "working"
    });
    let checked = work.row_of(parent, child);
    assert_eq!(checked["system_copy"]["state"], "ready", "{checked}");
    checked
}

fn queue_model_answer(pair: &mut Pair, parent: &str, message: bool) {
    pair.harness.take_calls();
    let (request, turn) = if message {
        (
            json!({"op":"send","thread":parent,"text":"Continue here.","model":MODEL}),
            Some(2),
        )
    } else {
        (json!({"op":"set-model","thread":parent,"model":MODEL}), None)
    };
    let outcome = pair
        .service
        .handle_request(PERSON, !message, false, &request, &mut pair.log);
    if message {
        let answer = outcome.reply.unwrap();
        assert_eq!(answer["reply"], "sent", "{answer}");
    } else {
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    }
    let calls = pair.harness.calls();
    assert!(
        calls.iter().any(|call| matches!(call,
            RecordedCall::SetSessionModel {thread_id, turn:t, ..} if thread_id == parent && *t == turn
        )),
        "{request}: {calls:?}"
    );
    pair.harness.buffer_events(
        parent,
        [HarnessEvent::ModelSet {
            thread_id: parent.into(),
            turn,
            model: MODEL.into(),
            catalog: None,
        }],
    );
}

#[test]
fn an_unread_probe_does_not_survive_an_immediate_parent_model_change() {
    let work = parent_in_folder(HarnessKind::Codex, WORKSPACE, false);
    let parent = work.parent.clone();
    let (mut work, children) = experiments(work, 1);
    let child = &children[0];
    let dir = work.pair._dir.0.clone();
    std::fs::write(dir.join("hold-probe"), "").unwrap();
    open_on(&mut work, child, "first", READS, "gpt");
    until(&mut work, "the isolation probe to start", |_| {
        dir.join("probing-copy").exists()
    });
    std::fs::remove_file(dir.join("hold-probe")).unwrap();
    let pair = &mut work.pair;
    assert!(pair.service.wait_for_copy_result_for_test(child));
    queue_model_answer(pair, &parent, false);
    std::fs::write(dir.join("discarded"), "").unwrap();
    let effects = pair.service.on_wake(&mut pair.log);
    let answer = effects.replies.iter().find(|r| r.peer_id == PERSON).unwrap();
    assert_eq!(answer.message["reply"], "model-set", "{}", answer.message);
    assert!(work.prompt_in(child, 1).is_none(), "brief sent using an unread probe");
    let task = work.row_of(&parent, child);
    assert_eq!(task["system_copy"]["id"], "c-1a2B3c4D");
    assert_eq!(task["system_copy"]["state"], "missing", "{task}");
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    assert_eq!(calls.matches("\"create\"").count(), 1, "{calls}");
    assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
}

#[test]
fn a_parent_message_with_a_new_model_or_access_cannot_dispatch_a_discarded_copy() {
    parent_message_change(false);
    parent_message_change(true);
}

fn parent_message_change(change_access: bool) {
    let work = parent_in_folder(HarnessKind::Codex, WORKSPACE, false);
    let parent = work.parent.clone();
    let (mut work, children) = experiments(work, 1);
    let child = &children[0];
    let checked = after_probe(&mut work, &parent, child);
    let pair = &mut work.pair;
    let release = pair.service.hold_prompt_folder_for_test(child).unwrap();
    let mode = "workspace-write+network";
    if change_access {
        pair.harness.set_session_model("main", MODEL);
        pair.service.on_harness_readable(&mut pair.log);
        pair.harness.take_calls();
        let request = json!({"op":"send","thread":parent,"text":"Continue here.","mode":mode});
        let answer = pair
            .service
            .handle_request(PERSON, false, false, &request, &mut pair.log);
        let answer = answer.reply.unwrap();
        assert_eq!(answer["reply"], "sent", "{answer}");
        let calls = pair.harness.calls();
        assert!(
            calls.iter().any(|call| matches!(call,
                RecordedCall::SetSessionMode {thread_id, turn:Some(2), ..} if thread_id == &parent
            )),
            "{request}: {calls:?}"
        );
        pair.harness.buffer_events(
            &parent,
            [HarnessEvent::ModeSet {
                thread_id: parent.clone(),
                turn: Some(2),
            }],
        );
    } else {
        queue_model_answer(pair, &parent, true);
    }
    pair.service.on_wake(&mut pair.log);
    std::fs::write(pair._dir.0.join("discarded"), "").unwrap();
    if change_access {
        super::asking::parent_reports(&mut work, HarnessKind::Codex, mode);
        assert!(work.prompt_in(&parent, 2).is_some());
    }
    release(&mut work.pair.service);
    assert!(
        work.prompt_in(child, 1).is_none(),
        "brief sent after a message changed the Model or access"
    );
    let task = work.row_of(&parent, child);
    assert_eq!(task["system_copy"]["id"], checked["system_copy"]["id"]);
    assert_eq!(task["system_copy"]["state"], "missing", "{task}");
}

#[test]
fn an_immediate_codex_model_change_or_access_change_cannot_send_the_brief_for_a_discarded_copy() {
    for (change_access, confirmed) in [(false, true), (true, false), (true, true)] {
        let work = parent_in_folder(HarnessKind::Codex, WORKSPACE, false);
        let parent = work.parent.clone();
        let (mut work, children) = experiments(work, 1);
        let child = &children[0];
        let checked = after_probe(&mut work, &parent, child);
        let pair = &mut work.pair;
        let release = pair.service.hold_prompt_folder_for_test(child).unwrap();
        let mode = "workspace-write+network";
        let (request, event, expected) = if change_access {
            (
                json!({"op":"set-mode","thread":parent,"mode":mode}),
                HarnessEvent::ModeSet {
                    thread_id: parent.clone(),
                    turn: None,
                },
                "mode-set",
            )
        } else {
            (
                json!({"op":"set-model","thread":parent,"model":MODEL}),
                HarnessEvent::ModelSet {
                    thread_id: parent.clone(),
                    turn: None,
                    model: MODEL.into(),
                    catalog: None,
                },
                "model-set",
            )
        };
        pair.harness.take_calls();
        let changing = pair
            .service
            .handle_request(PERSON, true, false, &request, &mut pair.log);
        assert!(changing.reply.is_none(), "{:?}", changing.reply);
        assert!(
            pair.harness.calls().iter().any(|call| matches!(call,
                RecordedCall::SetSessionModel {thread_id, turn:None, ..} |
                RecordedCall::SetSessionMode {thread_id, turn:None, ..} if *thread_id == parent
            )),
            "{request}"
        );
        pair.harness.buffer_events(&parent, [event]);
        let effects = pair.service.on_wake(&mut pair.log);
        let answer = effects.replies.iter().find(|r| r.peer_id == PERSON).unwrap();
        assert_eq!(answer.message["reply"], expected, "{}", answer.message);
        let dir = pair._dir.0.clone();
        std::fs::write(dir.join("discarded"), "").unwrap();
        if change_access && confirmed {
            let next = json!({"op":"send","thread":parent,"text":"Check the assignment."});
            let reply = person(&mut work.pair, &next);
            assert_eq!(reply["reply"], "sent", "{reply}");
            super::asking::parent_reports(&mut work, HarnessKind::Codex, mode);
            assert!(work.prompt_in(&parent, 2).is_some());
        }
        release(&mut work.pair.service);
        assert!(
            work.prompt_in(child, 1).is_none(),
            "brief sent for a discarded copy after {request}"
        );
        let task = work.row_of(&parent, child);
        assert_eq!(task["system_copy"]["id"], checked["system_copy"]["id"]);
        assert_eq!(task["state"], "failed", "{request}: {task}");
        assert_eq!(task["system_copy"]["ended"], true, "{request}: {task}");
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        if confirmed {
            assert_eq!(task["system_copy"]["state"], "missing", "{request}: {task}");
            assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
        } else {
            assert!(
                task["error"].as_str().unwrap().contains("confirm the parent’s access"),
                "{task}"
            );
            assert_eq!(calls.matches("\"list\"").count(), 1, "{calls}");
        }
    }
}

#[test]
fn a_harness_reported_mode_change_requires_fresh_isolation_before_a_copy_brief() {
    for (kind, initial, intermediate) in [
        (HarnessKind::Codex, WORKSPACE, "workspace-write+network"),
        (HarnessKind::ClaudeCode, FULL, "plan"),
        (HarnessKind::ClaudeCode, "auto", "plan"),
    ] {
        check_parent_transition(kind, initial, |work, changed| {
            super::asking::parent_reports(work, kind, if changed { intermediate } else { initial });
        });
    }
}

#[test]
fn codex_planning_requires_fresh_isolation_before_a_copy_brief() {
    check_parent_transition(HarnessKind::Codex, WORKSPACE, |work, on| {
        work.pair.harness.set_planning(&work.parent, on);
        work.pair.harness.push_event(HarnessEvent::PlanningChanged {
            thread_id: work.parent.clone(),
            session_id: "main".into(),
            on,
        });
        work.pair.service.on_harness_readable(&mut work.pair.log);
    });
}

#[test]
fn a_cancelled_queued_move_requires_fresh_isolation_before_a_copy_brief() {
    check_parent_transition(HarnessKind::Codex, WORKSPACE, |work, moving| {
        if moving {
            work.pair.harness.set_session_model("main", MODEL);
            work.pair.harness.set_session_mode("main", WORKSPACE);
            work.pair.service.on_harness_readable(&mut work.pair.log);
            work.pair.harness.take_calls();
            work.pair
                .db
                .execute(
                    "INSERT INTO queued (id,thread_id,turn_number,text,state,created_at,from_person)
                 VALUES ('earlier',?1,1,'Check the assignment','queued',5,1)",
                    [&work.parent],
                )
                .unwrap();
            work.pair.db.execute(
                "UPDATE threads SET harness_instance='codex',harness_name='codex',pre_move_harness_name=harness_name,pre_move_mode=mode,pre_move_model=?2 WHERE id=?1",
                [work.parent.as_str(), MODEL],
            ).unwrap();
            return;
        }
        let instance = "fake";
        let next =
            json!({"op":"send","thread":work.parent,"text":"Review the results.","instance":instance,"model":MODEL});
        let moved = by_person(&mut work.pair, &next);
        assert_eq!(moved["reply"], "queued", "{instance}: {moved}");
        let parent = work.parent.clone();
        assert!(work.prompt_in(&parent, 2).is_some());
        let calls = work.pair.harness.calls();
        assert!(
            !calls.iter().any(|call| matches!(call,
                RecordedCall::SetSessionModel {thread_id, ..} | RecordedCall::SetSessionMode {thread_id, ..}
                | RecordedCall::SetSessionEffort {thread_id, ..} if *thread_id == parent
            )),
            "{calls:?}"
        );
    });
}

fn nested_experiment() -> (Working, String, String, String) {
    let mut work = parent_in_folder(HarnessKind::ClaudeCode, FULL, false);
    work.limits(3, 4);
    let root = work.parent.clone();
    let parent = work.chain(&["claude"]).pop().unwrap();
    work.parent.clone_from(&parent);
    let (work, mut children) = experiments(work, 1);
    (work, root, parent, children.pop().unwrap())
}

fn finish_ancestor_report(work: &mut Working, root: &str) {
    work.finishes(root, 1);
    let report = work.prompt_in(root, 2).unwrap();
    assert!(report.contains("Results for turn 1"), "{report}");
    work.finishes(root, 2);
}

#[test]
fn an_ancestor_setting_the_same_model_requires_fresh_isolation() {
    let (mut work, root, parent, child) = nested_experiment();
    finish_ancestor_report(&mut work, &root);
    let checked = after_probe(&mut work, &parent, &child);
    let release = work.pair.service.hold_prompt_folder_for_test(&child).unwrap();
    queue_model_answer(&mut work.pair, &root, false);
    let effects = work.pair.service.on_wake(&mut work.pair.log);
    let answer = effects.replies.iter().find(|r| r.peer_id == PERSON).unwrap();
    assert_eq!(answer.message["reply"], "model-set", "{}", answer.message);
    std::fs::write(work.pair._dir.0.join("discarded"), "").unwrap();
    release(&mut work.pair.service);
    assert!(work.prompt_in(&child, 1).is_none(), "brief sent for a discarded copy");
    check_discarded(&mut work, &parent, &child, &checked);
}

#[test]
fn an_ancestor_setting_read_only_holds_copy_work_and_refuses_the_brief() {
    let (mut work, root, parent, child) = nested_experiment();
    finish_ancestor_report(&mut work, &root);
    after_probe(&mut work, &parent, &child);
    let pair = &mut work.pair;
    let release = pair.service.hold_prompt_folder_for_test(&child).unwrap();
    let request = json!({"op":"set-mode","thread":root,"mode":"plan"});
    let changing = pair
        .service
        .handle_request(PERSON, true, false, &request, &mut pair.log);
    assert!(changing.reply.is_none(), "{:?}", changing.reply);
    assert!(pair.harness.calls().iter().any(|call| matches!(call,
        RecordedCall::SetSessionMode {thread_id, turn:None, ..} if *thread_id == root
    )));
    assert_eq!(pair.service.copy_waiting_for_parent_for_test(&child, 1), Some(true));
    release(&mut pair.service);
    pair.service.on_wake(&mut pair.log);
    assert!(!pair.harness.calls().iter().any(|call| matches!(call,
        RecordedCall::SendPrompt {thread_id, ..} if *thread_id == child
    )));
    pair.harness.set_session_mode("main", "plan");
    pair.harness.push_event(HarnessEvent::ModeSet {
        thread_id: root,
        turn: None,
    });
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(pair.service.copy_waiting_for_parent_for_test(&child, 1), None);
    assert!(work.prompt_in(&child, 1).is_none());
    assert_ne!(work.task_of(&child), "working");
}

#[test]
fn an_ancestor_changing_access_requires_fresh_isolation_before_a_copy_brief() {
    let (mut work, root, parent, child) = nested_experiment();
    let child = &child;
    let checked = after_probe(&mut work, &parent, child);
    let release = work.pair.service.hold_prompt_folder_for_test(child).unwrap();
    let dir = work.pair._dir.0.clone();
    std::fs::write(dir.join("discarded"), "").unwrap();
    work.pair
        .harness
        .push_events(["plan", FULL].map(|mode| HarnessEvent::CatalogUpdated {
            thread_id: root.clone(),
            catalog: None,
            current_model: None,
            current_mode: Some(mode.into()),
            effort_changed: false,
        }));
    work.pair.service.on_harness_readable(&mut work.pair.log);
    release(&mut work.pair.service);
    assert!(
        work.prompt_in(child, 1).is_none(),
        "brief sent for a discarded copy after an ancestor changed access"
    );
    check_discarded(&mut work, &parent, child, &checked);
}

fn check_parent_transition(kind: HarnessKind, initial: &str, report: impl Fn(&mut Working, bool)) {
    let (mut work, children) = experiments(parent_in_folder(kind, initial, false), 1);
    let parent = work.parent.clone();
    let child = &children[0];
    let checked = after_probe(&mut work, &parent, child);
    let release = work.pair.service.hold_prompt_folder_for_test(child).unwrap();
    let dir = work.pair._dir.0.clone();
    report(&mut work, true);
    std::fs::write(dir.join("discarded"), "").unwrap();
    report(&mut work, false);
    release(&mut work.pair.service);
    assert!(
        work.prompt_in(child, 1).is_none(),
        "brief sent for a discarded copy after a reported mode change on {kind:?}"
    );
    check_discarded(&mut work, &parent, child, &checked);
}

fn check_discarded(work: &mut Working, parent: &str, child: &str, checked: &Value) {
    let task = work.row_of(parent, child);
    assert_eq!(task["system_copy"]["id"], checked["system_copy"]["id"]);
    assert_eq!(task["system_copy"]["state"], "missing", "{task}");
    let calls = std::fs::read_to_string(work.pair._dir.0.join("calls")).unwrap();
    assert_eq!(calls.matches("\"create\"").count(), 1, "{calls}");
    assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
}

#[test]
fn a_cached_model_change_after_idle_requires_fresh_isolation() {
    let work = parent_in_folder(HarnessKind::Codex, WORKSPACE, false);
    let parent = work.parent.clone();
    let (mut work, children) = experiments(work, 1);
    let child = &children[0];
    let checked = after_probe(&mut work, &parent, child);
    let pair = &mut work.pair;
    let release = pair.service.hold_prompt_folder_for_test(child).unwrap();
    pair.service
        .advance_quiet_for_test(&parent, DEFAULT_IDLE_TIMEOUT * 5)
        .unwrap();
    pair.service.on_wake(&mut pair.log);
    pair.harness.take_calls();
    let request = json!({"op":"set-model","thread":parent,"model":MODEL});
    let outcome = pair
        .service
        .handle_request(PERSON, true, false, &request, &mut pair.log);
    assert_eq!(outcome.reply.unwrap()["reply"], "model-set");
    assert!(
        !pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SetSessionModel { .. }))
    );
    let dir = pair._dir.0.clone();
    std::fs::write(dir.join("discarded"), "").unwrap();
    release(&mut pair.service);
    assert!(
        work.prompt_in(child, 1).is_none(),
        "brief sent for discarded copy after a cached change"
    );
    let task = work.row_of(&parent, child);
    assert_eq!(task["system_copy"]["id"], checked["system_copy"]["id"]);
    assert_eq!(task["system_copy"]["state"], "missing", "{task}");
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    assert_eq!(calls.matches("\"create\"").count(), 1, "{calls}");
    assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
}

#[test]
fn a_parent_model_change_during_the_final_folder_check_requires_fresh_isolation() {
    for (discard, folder_first) in [(true, true), (true, false), (false, true)] {
        let (mut work, children) = experiments(parent_on(HarnessKind::ClaudeCode, FULL), 1);
        let parent = work.parent.clone();
        let child = &children[0];
        let dir = work.pair._dir.0.clone();
        let checked = after_probe(&mut work, &parent, child);
        let pair = &mut work.pair;
        let release = pair.service.hold_prompt_folder_for_test(child).unwrap();
        let request = json!({"op":"set-model","thread":parent,"model":MODEL});
        let changing = pair
            .service
            .handle_request(PERSON, true, false, &request, &mut pair.log);
        assert!(changing.reply.is_none(), "{:?}", changing.reply);
        pair.wait_for(|call| {
            matches!(call,
                RecordedCall::SetSessionModel {thread_id, turn:None, ..} if *thread_id == parent
            )
        });
        let later = if folder_first {
            release(&mut pair.service);
            until(&mut work, "the folder result during the model change", |work| {
                !work.pair.service.checking_prompt_folder_for_test(child)
            });
            None
        } else {
            Some(release)
        };
        let pair = &mut work.pair;
        assert!(!pair.harness.calls().iter().any(|call| matches!(call,
            RecordedCall::SendPrompt {thread_id,..} if thread_id == child
        )));
        if discard {
            std::fs::write(dir.join("discarded"), "").unwrap();
        }
        pair.harness.push_event(HarnessEvent::ModelSet {
            thread_id: parent.clone(),
            turn: None,
            model: MODEL.into(),
            catalog: None,
        });
        let effects = pair.service.on_harness_readable(&mut pair.log);
        let answer = effects.replies.iter().find(|r| r.peer_id == PERSON).unwrap();
        assert_eq!(answer.message["reply"], "model-set", "{}", answer.message);
        if let Some(release) = later {
            release(&mut pair.service);
        }
        let sent = work.prompt_in(child, 1);
        assert_eq!(
            sent.is_none(),
            discard,
            "discard={discard}, folder_first={folder_first}"
        );
        let task = work.row_of(&parent, child);
        assert_eq!(task["system_copy"]["id"], checked["system_copy"]["id"]);
        assert_eq!(
            task["system_copy"]["state"],
            if discard { "missing" } else { "ready" },
            "{task}"
        );
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        assert_eq!(calls.matches("\"create\"").count(), 1, "{calls}");
        assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
        assert_eq!(
            calls.matches("/usr/bin/true").count(),
            if discard { 1 } else { 2 },
            "{calls}"
        );
    }
}

#[test]
fn a_system_copy_cannot_continue_setup_after_its_harness_group_disappears() {
    use std::fs;
    let mut work = parent_on(HarnessKind::ClaudeCode, FULL);
    let parent = work.parent.clone();
    let dir = work.pair._dir.0.clone();
    let root = dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    work.pair
        .service
        .set_cgroup_root_for_test(root.clone(), &mut work.pair.log);
    let (mut work, children) = experiments(work, 1);
    let child = &children[0];
    drive_harness_start(&mut work.pair.service, &mut work.pair.log, child);
    let group = work.pair.service.place_thread_for_test(child).unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(dir.join("hold-create"), "").unwrap();
    open_on(&mut work, child, "first", READS, "gpt");
    until(&mut work, "the copy creator to start", |_| {
        dir.join("creating-copy").exists()
    });
    let placed = fs::read(group.join("cgroup.procs")).unwrap();
    fs::rename(&group, root.join("retired")).unwrap();
    fs::remove_file(dir.join("hold-create")).unwrap();
    assert!(!placed.is_empty());
    assert!(work.prompt_in(child, 1).is_none());
    let task = work.row_of(&parent, child);
    assert_eq!(task["state"], "failed", "{task}");
    assert_eq!(task["system_copy"]["state"], "unavailable", "{task}");
    assert!(!group.exists());
    let calls = fs::read_to_string(dir.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.contains("\"create\""), "{calls}");
}

#[test]
fn an_expired_copy_retry_waiting_behind_another_creator_cannot_start() {
    let (mut work, children) = experiments(parent_on(HarnessKind::ClaudeCode, FULL), 2);
    let parent = work.parent.clone();
    let (first, second) = (&children[0], &children[1]);
    let dir = work.pair._dir.0.clone();
    for file in ["pair", "store-busy", "hold-busy", "hold-create"] {
        std::fs::write(dir.join(file), "").unwrap();
    }
    open_on(&mut work, first, "first", READS, "gpt");
    until(&mut work, "the external busy answer", |_| dir.join("busy-pid").exists());
    open_on(&mut work, second, "second", READS, "gpt");
    until(&mut work, "the next creator in the queue", |work| {
        work.text(
            "SELECT CAST(system_copy->>'$.revision' AS TEXT) FROM tasks WHERE child_thread=?1",
            second,
        ) == "1"
    });
    std::fs::remove_file(dir.join("hold-busy")).unwrap();
    until(&mut work, "the other creator to start", |_| {
        dir.join("creating-copy").exists()
    });
    assert!(work.pair.service.expire_copy_retry_for_test(first));
    assert_eq!(work.pair.service.poll_timeout_ms(), 0);
    assert!(work.prompt_in(first, 1).is_none());
    std::fs::remove_file(dir.join("hold-create")).unwrap();
    assert!(work.prompt_in(second, 1).is_some());
    let task = work.row_of(&parent, first);
    assert_eq!(task["state"], "failed", "{task}");
    assert_eq!(task["system_copy"]["state"], "failed", "{task}");
    assert_eq!(task["error"], crowbar_protocol::describe::SYSTEM_COPY_BUSY, "{task}");
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    assert_eq!(calls.matches(first).count(), 1, "{calls}");
    assert_eq!(calls.matches("\"create\"").count(), 2, "{calls}");
}

#[test]
fn a_group_pause_holds_a_system_copy_brief_until_the_copy_is_checked_again() {
    use std::fs;
    for (at_folder, resume_early, discard) in [
        (false, false, true),
        (false, true, false),
        (true, true, true),
        (true, false, false),
    ] {
        let (mut work, children) = experiments(parent_on(HarnessKind::ClaudeCode, FULL), 1);
        let parent = work.parent.clone();
        let child = &children[0];
        let dir = work.pair._dir.0.clone();
        let mut folder = if at_folder {
            after_probe(&mut work, &parent, child);
            Some(work.pair.service.hold_prompt_folder_for_test(child).unwrap())
        } else {
            fs::write(dir.join("hold-probe"), "").unwrap();
            open_on(&mut work, child, "first", READS, "gpt");
            until(&mut work, "the isolation check to start", |_| {
                dir.join("probing-copy").exists()
            });
            None
        };
        let group = work.row_of(&parent, child)["group"].clone();
        let control = |op: &str| json!({"op":op,"thread":parent,"group":group});
        let pause = by_person(&mut work.pair, &control("pause-group"));
        if !at_folder {
            fs::remove_file(dir.join("hold-probe")).unwrap();
            assert!(work.pair.service.wait_for_copy_result_for_test(child));
        }
        assert_eq!(pause["reply"], "ok", "{pause}");
        if !resume_early {
            if let Some(release) = folder.take() {
                release(&mut work.pair.service);
            }
            work.pair.service.on_wake(&mut work.pair.log);
        }
        if discard {
            fs::write(dir.join("discarded"), "").unwrap();
        }
        let prompts = |work: &Working| {
            work.pair
                .harness
                .calls()
                .iter()
                .filter(|call| {
                    matches!(call,
                        RecordedCall::SendPrompt { thread_id, .. } if thread_id == child
                    )
                })
                .count()
        };
        assert_eq!(prompts(&work), 0);
        let resume = by_person(&mut work.pair, &control("resume-group"));
        assert_eq!(resume["reply"], "ok", "{resume}");
        if let Some(release) = folder {
            release(&mut work.pair.service);
        }
        assert_eq!(
            work.prompt_in(child, 1).is_none(),
            discard,
            "folder={at_folder} early={resume_early}"
        );
        work.pair.service.on_wake(&mut work.pair.log);
        assert_eq!(prompts(&work), usize::from(!discard));
        let task = work.row_of(&parent, child);
        assert_eq!(
            task["system_copy"]["state"],
            if discard { "missing" } else { "ready" },
            "{task}"
        );
        let calls = fs::read_to_string(dir.join("calls")).unwrap();
        assert_eq!(calls.matches("\"create\"").count(), 1, "{calls}");
        assert_eq!(calls.matches("\"list\"").count(), 2, "{calls}");
        assert_eq!(
            calls.matches("/usr/bin/true").count(),
            if discard { 1 } else { 2 },
            "{calls}"
        );
    }
}

#[test]
fn stopping_a_group_during_paused_system_copy_setup_cannot_start_a_new_check() {
    use std::fs;
    let (mut work, children) = experiments(parent_on(HarnessKind::ClaudeCode, FULL), 1);
    let parent = work.parent.clone();
    let child = &children[0];
    let dir = work.pair._dir.0.clone();
    fs::write(dir.join("hold-create"), "").unwrap();
    open_on(&mut work, child, "first", READS, "gpt");
    until(&mut work, "the copy creator to start", |_| {
        dir.join("creating-copy").exists()
    });
    let group = work.row_of(&parent, child)["group"].clone();
    let control = |op: &str| json!({"op":op,"thread":parent,"group":group});
    let pause = by_person(&mut work.pair, &control("pause-group"));
    fs::remove_file(dir.join("hold-create")).unwrap();
    assert_eq!(pause["reply"], "ok", "{pause}");
    assert!(work.pair.service.wait_for_copy_result_for_test(child));
    work.pair.service.on_wake(&mut work.pair.log);
    let stopped = by_person(&mut work.pair, &control("stop-group"));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    let resume = by_person(&mut work.pair, &control("resume-group"));
    assert_eq!(resume["code"], "refused", "{resume}");
    assert!(work.prompt_in(child, 1).is_none());
    let task = work.row_of(&parent, child);
    assert_eq!(task["state"], "stopped", "{task}");
    let calls = fs::read_to_string(dir.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 1, "{calls}");
}

fn start_busy_copy(work: &mut Working, child: &str) {
    use std::fs;
    let dir = work.pair._dir.0.clone();
    for file in ["store-busy", "hold-busy"] {
        fs::write(dir.join(file), "").unwrap();
    }
    open_on(work, child, "first", READS, "gpt");
    until(work, "the external busy answer", |_| dir.join("busy-pid").exists());
}

fn deliver_busy(work: &mut Working, child: &str) {
    std::fs::remove_file(work.pair._dir.0.join("hold-busy")).unwrap();
    assert!(work.pair.service.wait_for_copy_error_for_test(child));
    work.pair.service.on_wake(&mut work.pair.log);
}

fn check_copy_calls(work: &Working, child: &str, creates: usize, prompts: usize) {
    let calls = std::fs::read_to_string(work.pair._dir.0.join("calls")).unwrap();
    assert_eq!(calls.matches("\"create\"").count(), creates, "{calls}");
    let sent = work
        .pair
        .harness
        .calls()
        .iter()
        .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == child))
        .count();
    assert_eq!(sent, prompts);
}

fn pause_busy_copy(pause_before_answer: bool) {
    let (mut work, children) = experiments(parent_on(HarnessKind::ClaudeCode, FULL), 1);
    let parent = work.parent.clone();
    let child = &children[0];
    start_busy_copy(&mut work, child);
    let group = work.row_of(&parent, child)["group"].clone();
    let control = |op: &str| json!({"op":op,"thread":parent,"group":group});
    if pause_before_answer {
        assert!(work.pair.service.expire_active_creation_for_test(child));
    } else {
        deliver_busy(&mut work, child);
        assert!(work.pair.service.expire_copy_retry_for_test(child));
    }
    let pause = by_person(&mut work.pair, &control("pause-group"));
    assert_eq!(pause["reply"], "ok", "{pause}");
    if pause_before_answer {
        deliver_busy(&mut work, child);
    }
    work.pair.service.on_wake(&mut work.pair.log);
    let row = work.row_of(&parent, child);
    assert_eq!(row["pause"]["state"], "paused", "{row}");
    assert_eq!(row["state"], "working", "{row}");
    check_copy_calls(&work, child, 1, 0);
    let resume = by_person(&mut work.pair, &control("resume-group"));
    assert_eq!(resume["reply"], "ok", "{resume}");
    assert!(work.prompt_in(child, 1).is_some(), "{}", work.row_of(&parent, child));
    work.pair.service.on_wake(&mut work.pair.log);
    check_copy_calls(&work, child, 2, 1);
}

#[test]
fn a_queued_busy_copy_retry_survives_a_group_pause() {
    pause_busy_copy(false);
}

#[test]
fn a_busy_copy_answer_received_during_pause_retries_once_on_resume() {
    pause_busy_copy(true);
}

#[test]
fn promoting_the_parent_releases_a_busy_copy_retry_with_its_inherited_pause() {
    for (answered, own_pause) in [(true, false), (false, false), (true, true)] {
        let mut work = parent_in_folder(HarnessKind::ClaudeCode, FULL, false);
        work.limits(3, 4);
        let root = work.parent.clone();
        let parent = work.chain(&["claude"]).pop().unwrap();
        let child = assign_experiments(&mut work, &parent, 1).pop().unwrap();
        start_busy_copy(&mut work, &child);
        let nested = work.row_of(&parent, &child)["group"].clone();
        let local = |op: &str| json!({"op":op,"thread":parent,"group":nested});
        if own_pause {
            assert_eq!(by_person(&mut work.pair, &local("pause-group"))["reply"], "ok");
        }
        let group = work.row_of(&root, &parent)["group"].clone();
        let pause = json!({"op":"pause-group","thread":root,"group":group});
        assert_eq!(by_person(&mut work.pair, &pause)["reply"], "ok");
        let held = work.row_of(&parent, &child);
        assert_eq!(held["pause"]["inherited"], true, "{held}");
        if answered {
            deliver_busy(&mut work, &child);
        }
        let promote = json!({"op":"promote","thread":parent,"task":work.task_id(&parent)});
        let promoted = by_person(&mut work.pair, &promote);
        assert_eq!(promoted["reply"], "ok", "{promoted}");
        if own_pause {
            work.pair.service.on_wake(&mut work.pair.log);
            let local_pause = work.row_of(&parent, &child);
            assert_eq!(local_pause["pause"]["state"], "paused", "{local_pause}");
            check_copy_calls(&work, &child, 1, 0);
            assert_eq!(by_person(&mut work.pair, &local("resume-group"))["reply"], "ok");
        }
        let released = work.row_of(&parent, &child);
        assert_eq!(released["pause"]["state"], "released", "{released}");
        if !answered {
            deliver_busy(&mut work, &child);
        }
        assert!(work.prompt_in(&child, 1).is_some(), "{}", work.row_of(&parent, &child));
        work.pair.service.on_wake(&mut work.pair.log);
        check_copy_calls(&work, &child, 2, 1);
    }
}

#[test]
fn promoting_a_continued_parent_releases_a_busy_copy_under_its_earlier_assignment() {
    let mut work = parent_in_folder(HarnessKind::ClaudeCode, FULL, false);
    work.limits(3, 5);
    let root = work.parent.clone();
    let assign = |work: &mut Working, key: &str, assignments: &[Value]| {
        let request = json!({
            "op":"delegate","thread":root,"turn":1,"key":key,"report":"group","assignments":assignments
        });
        let given = by_person(&mut work.pair, &request);
        assert_eq!(given["reply"], "delegated", "{given}");
        given
    };
    let choice = asking::assign("claude");
    let model = choice["model"].as_str().unwrap();
    let first = assign(&mut work, "first", &[choice.clone(), choice.clone()]);
    let parent = first["tasks"][0]["child"].as_str().unwrap();
    work.opens(parent, 1, model);
    work.opens(first["tasks"][1]["child"].as_str().unwrap(), 1, model);
    let child = assign_experiments(&mut work, parent, 1).pop().unwrap();
    start_busy_copy(&mut work, &child);
    work.breaks_off(parent, 1);
    let later = assign(&mut work, "later", &[with("claude", &json!({"continue_child":parent}))]);
    work.opens(parent, 2, model);
    let pause = json!({"op":"pause-group","thread":root,"group":first["group"]});
    assert_eq!(by_person(&mut work.pair, &pause)["reply"], "ok");
    let held = work.row_of(parent, &child);
    assert_eq!(held["pause"]["inherited"], true, "{held}");
    deliver_busy(&mut work, &child);
    let promote = json!({"op":"promote","thread":parent,"task":later["tasks"][0]["task"]});
    let pair = &mut work.pair;
    let outcome = pair
        .service
        .handle_request(PERSON, true, false, &promote, &mut pair.log);
    assert_eq!(outcome.reply.unwrap()["reply"], "ok");
    let released = work.row_of(parent, &child);
    let updates = branches::task_rows(outcome.broadcasts);
    let nested: Vec<_> = updates.iter().filter(|task| task["id"] == held["id"]).collect();
    assert!(work.prompt_in(&child, 1).is_some(), "{}", work.row_of(parent, &child));
    assert_eq!(released["pause"]["state"], "released", "{released}");
    assert_eq!(
        released["pause"]["revision"],
        held["pause"]["revision"].as_u64().unwrap() + 1
    );
    assert_eq!(nested, [&released]);
    work.pair.service.on_wake(&mut work.pair.log);
    check_copy_calls(&work, &child, 2, 1);
}

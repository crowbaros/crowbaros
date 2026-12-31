use super::*;

fn delegate(dir: &TempDir, book: &TempDir, chapter: &TempDir) -> (Service, FakeHarnessHandle, Log, String) {
    start_delegate(dir, Some(book), chapter)
}

pub(super) fn start_delegate(
    dir: &TempDir,
    book: Option<&TempDir>,
    chapter: &TempDir,
) -> (Service, FakeHarnessHandle, Log, String) {
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(dir, full_capabilities(), None, config);
    if let Some(book) = book {
        register(&mut svc, &mut log, book);
    }
    let start = json!({"op":"send","text":"Check this chapter","cwd":chapter.0,"mode":"read-only+never"});
    let sent = send_reply(&mut svc, &mut log, &start);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, parent, "main", "read-only+never");
    wait_for_project_prompt(&mut svc, &handle, &mut log, parent, 1);
    handle.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: parent.into(),
        session_id: Some("main".into()),
        mode: "read-only+never".into(),
        configured: "read-only".into(),
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    read_neon(&mut svc, &handle, &mut log, chapter);
    let request = json!({"op":"delegate","thread":parent,"turn":1,"key":"chapter","assignments":[
        {"instance":"fake","model":"org/neon-8","effort":"high","brief":"Check the ending.","access":"commands"}]});
    let assigned = send_reply(&mut svc, &mut log, &request);
    assert_eq!(assigned["reply"], "delegated", "{assigned}");
    let child = assigned["tasks"][0]["child"].as_str().unwrap();
    drive_harness_start(&mut svc, &mut log, child);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().contains(&RecordedCall::EnsureSession {
        thread_id: child.into(),
        cwd: chapter.0.to_str().unwrap().into(),
        turn: 1,
        existing_session_id: None,
    }));
    (svc, handle, log, child.to_owned())
}

pub(super) fn session_ready(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    child: &str,
    catalog: ModelCatalog,
) {
    handle.set_session_mode("review", "read-only+never");
    let mut options = levels("low");
    options.extend(levels("high"));
    handle.set_session_effort(
        "review",
        EffortSelector {
            current: "high".into(),
            options,
        },
    );
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: child.into(),
        session_id: "review".into(),
        afresh: false,
        catalog: Some(catalog),
        current_model: Some("org/neon-8".into()),
    });
    svc.on_harness_readable(log);
}

pub(super) fn ready(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, child: &str, catalog: ModelCatalog) {
    session_ready(svc, handle, log, child, catalog);
    let idle = svc.wait_poll_fds().len();
    svc.on_wake(log);
    finish_checks(svc, log, idle);
}

fn finished_delegate(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, Value) {
    let (mut svc, handle, mut log, child) = delegate(dir, book, book);
    ready(&mut svc, &handle, &mut log, &child, neon());
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 1, .. }))
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    svc.on_wake(&mut log);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    let task = record["parent"]["task"].as_str().unwrap();
    let recheck = json!({"op":"recheck","thread":child,"task":task,"text":"Check the new ending."});
    handle.take_calls();
    (svc, handle, log, recheck)
}

#[test]
fn rechecking_a_delegate_refreshes_the_verified_catalog_and_sends_the_prompt_once() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, recheck) = finished_delegate(&dir, &book);
    let child = recheck["thread"].as_str().unwrap();
    let sent = svc
        .handle_request(4, false, false, &recheck, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 4));
    assert_eq!(sent["turn"], 2, "{sent}");
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    assert_eq!(latest_author(&db, child), (2, true));
    drive_harness_start(&mut svc, &mut log, child);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().contains(&RecordedCall::EnsureSession {
        thread_id: child.into(),
        cwd: book.0.to_str().unwrap().into(),
        turn: 2,
        existing_session_id: Some("review".into()),
    }));
    let mut catalog = neon();
    catalog.models[0].name = "Revised Neon".into();
    ready(&mut svc, &handle, &mut log, child, catalog);
    assert!(matches!(handle.take_calls().as_slice(), [
        RecordedCall::SendPrompt { thread_id, turn: 2, session_id, text, .. }
    ] if thread_id == child && session_id == "review" && text == "Check the new ending."));
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Revised Neon", "low");
}

#[test]
fn a_recheck_revalidates_the_assignment_and_obeys_stop_and_disconnect_during_the_folder_check() {
    for action in ["stop", "stop-all", "disconnect", "archive-parent"] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, recheck) = finished_delegate(&dir, &book);
        let child = recheck["thread"].as_str().unwrap();
        let idle = svc.wait_poll_fds().len();
        assert!(svc.handle_request(4, false, false, &recheck, &mut log).reply.is_none());
        match action {
            "disconnect" => svc.on_peer_gone(4),
            "archive-parent" => {
                let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
                assert_eq!(
                    db.execute("UPDATE threads SET archived=1 WHERE id<>?1", [child])
                        .unwrap(),
                    1
                );
                assert_eq!(project_reply(&mut svc, &mut log, 4)["code"], "refused");
            }
            op => {
                let request = if op == "stop" {
                    json!({"op":op,"thread":child})
                } else {
                    json!({"op":op})
                };
                assert_eq!(
                    svc.handle_request(5, true, false, &request, &mut log).reply.unwrap()["reply"],
                    "ok"
                );
                let replies = svc.take_peer_replies();
                assert_eq!(replies.len(), 1);
                assert_eq!(replies[0].peer_id, 4);
                assert_eq!(replies[0].message["code"], "refused");
            }
        }
        finish_checks(&mut svc, &mut log, idle);
        assert!(!handle.calls().iter().any(|call| matches!(call, RecordedCall::EnsureSession { thread_id, .. } | RecordedCall::SendPrompt { thread_id, .. } if thread_id == child)));
    }
}

#[test]
fn two_concurrent_rechecks_cannot_steer_each_other() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, recheck) = finished_delegate(&dir, &book);
    for peer in [4, 5] {
        assert!(
            svc.handle_request(peer, false, false, &recheck, &mut log)
                .reply
                .is_none()
        );
    }
    let replies = project_replies(&mut svc, &mut log, 2);
    assert_eq!(
        replies
            .iter()
            .filter(|r| r.message["turn"] == 2 && r.message["reply"] == "sent")
            .count(),
        1
    );
    assert_eq!(replies.iter().filter(|r| r.message["code"] == "working").count(), 1);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { .. }))
    );
}

#[test]
fn a_delegate_opened_before_registration_cannot_use_the_new_projects_offers() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, child) = start_delegate(&dir, None, &book);
    let idle = svc.wait_poll_fds().len();
    register(&mut svc, &mut log, &book);
    finish_checks(&mut svc, &mut log, idle);
    read_neon(&mut svc, &handle, &mut log, &book);
    handle.take_calls();
    ready(&mut svc, &handle, &mut log, &child, neon());
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "org/neon-8", "high");
}

#[test]
fn a_delegate_refreshes_the_verified_project_catalog_and_receives_its_brief_once() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, child) = delegate(&dir, &book, &chapter);
    ready(&mut svc, &handle, &mut log, &child, neon());
    assert!(matches!(handle.take_calls().as_slice(), [
        RecordedCall::SendPrompt { thread_id, turn: 1, session_id, text, .. }
    ] if thread_id == &child && session_id == "review" && text.contains("Check the ending.")));
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "Neon 8", "low");
    drop(svc);
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "Neon 8", "low");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_replaced_delegate_folder_keeps_its_own_catalog_and_receives_no_brief() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, child) = delegate(&dir, &book, &chapter);
    replace_project(&dir, &chapter);
    read_neon(&mut svc, &handle, &mut log, &chapter);
    handle.take_calls();
    ready(&mut svc, &handle, &mut log, &child, neon());
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "org/neon-8", "high");
}

#[test]
fn the_delegate_prompt_rechecks_the_offer_returned_by_the_child_session() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, child) = delegate(&dir, &book, &book);
    let mut updated = one_model_catalog("replacement");
    updated.efforts.insert("replacement".into(), levels("medium"));
    ready(&mut svc, &handle, &mut log, &child, updated);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    check_offers(&mut svc, &mut log, &book, "replacement", "replacement", "medium");
}

fn interrupted_delegate(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, String, Value) {
    interrupted_delegate_with(dir, book, true)
}

fn interrupted_delegate_with(
    dir: &TempDir,
    book: &TempDir,
    saved_models: bool,
) -> (Service, FakeHarnessHandle, Log, String, Value) {
    let (svc, _, _, child) = delegate(dir, book, book);
    drop(svc);
    if !saved_models {
        let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
        assert_ne!(db.execute("DELETE FROM harness_catalogs", []).unwrap(), 0);
    }
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(dir, full_capabilities(), None, config);
    let previous = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(previous["turns"][0]["state"], "interrupted", "{previous}");
    let parent = &previous["parent"]["thread"];
    let history = send_reply(&mut svc, &mut log, &json!({"op":"tasks","thread":parent}));
    let task = &history["tasks"][0];
    assert_eq!(task["recovery"]["state"], "unsent", "{task}");
    let recover = json!({"op":"recover-tasks","thread":parent,"group":task["group"],
        "revision":task["recovery"]["revision"],"action":{"kind":"resume","task":task["id"]}});
    handle.take_calls();
    (svc, handle, log, child, recover)
}

#[test]
fn group_stop_closes_a_pending_recovery_during_the_folder_check() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _, recover) = interrupted_delegate(&dir, &book);
    let parent = &recover["thread"];
    let check = svc.handle_request(3, true, false, &recover, &mut log);
    assert!(check.reply.is_none(), "{:?}", check.reply);
    let stop = json!({"op":"stop-group","thread":parent,"group":recover["group"]});
    let stopped = svc.handle_request(4, true, false, &stop, &mut log);
    assert_eq!(stopped.reply.unwrap()["reply"], "ok");
    let (cancelled, later) = project_result(&mut svc, &mut log, 3);
    let notices = stopped
        .broadcasts
        .iter()
        .chain(&later)
        .filter(|b| b.message["task"]["group_stopped"] == true)
        .count();
    assert_eq!(notices, 1);
    assert_eq!(cancelled["code"], "refused", "{cancelled}");
    assert_eq!(cancelled["request"], recover["group"]);
    let history = send_reply(&mut svc, &mut log, &json!({"op":"tasks","thread":parent}));
    assert_eq!(history["tasks"][0]["group_stopped"], true);
    assert_eq!(history["tasks"][0]["child"]["turn"], 1);
    assert_eq!(send_reply(&mut svc, &mut log, &recover)["code"], "refused");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_decision_about_interrupted_work_reads_models_lever_has_not_saved_and_ends_with_the_read() {
    for ends in ["read", "failed", "stop-group", "disconnect"] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, child, recover) = interrupted_delegate_with(&dir, &book, false);
        let cwd = book.0.to_str().unwrap();
        let idle = svc.wait_poll_fds().len();
        assert!(svc.handle_request(3, true, false, &recover, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        finish_checks(&mut svc, &mut log, idle);
        assert!(
            handle
                .take_calls()
                .contains(&RecordedCall::ProbeModels { cwd: cwd.into() }),
            "{ends}"
        );
        let result = match ends {
            "failed" => Err("The harness gave no answer.".into()),
            _ => Ok(one_model_catalog("org/neon-8")),
        };
        let stop = json!({"op":"stop-group","thread":recover["thread"],"group":recover["group"]});
        match ends {
            "stop-group" => assert_eq!(send_reply(&mut svc, &mut log, &stop)["reply"], "ok"),
            "disconnect" => svc.on_peer_gone(3),
            _ => {}
        }
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: cwd.into(),
            result,
        });
        let answered = svc.on_harness_readable(&mut log).replies;
        let answer = answered.into_iter().find(|reply| reply.peer_id == 3);
        if ends == "read" {
            finish_checks(&mut svc, &mut log, idle);
            assert!(handle.take_calls().contains(&RecordedCall::ProbeEfforts {
                cwd: cwd.into(),
                model: "org/neon-8".into(),
            }));
            handle.push_event(HarnessEvent::EffortsProbed {
                target: EffortTarget::new(cwd, "org/neon-8"),
                result: Ok(levels("high")),
            });
            svc.on_harness_readable(&mut log);
            assert_eq!(project_reply(&mut svc, &mut log, 3)["reply"], "ok");
            drive_harness_start(&mut svc, &mut log, &child);
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable(&mut log);
            ready(&mut svc, &handle, &mut log, &child, neon());
            wait_for_project_prompt(&mut svc, &handle, &mut log, &child, 2);
            assert_eq!(send_reply(&mut svc, &mut log, &recover)["code"], "refused");
            continue;
        }
        if ends == "disconnect" {
            finish_checks(&mut svc, &mut log, idle);
            assert!(answer.is_none());
        } else {
            let refusal = answer.map_or_else(|| project_reply(&mut svc, &mut log, 3), |reply| reply.message);
            let reason = match ends {
                "failed" => "Models for this folder have not been checked",
                _ => "The assignments were stopped before recovery.",
            };
            assert_eq!(refusal["code"], "refused", "{refusal}");
            assert_eq!(refusal["message"], reason, "{refusal}");
            assert_eq!(refusal["request"], recover["group"], "{refusal}");
        }
        let history = json!({"op":"tasks","thread":recover["thread"]});
        let task = &send_reply(&mut svc, &mut log, &history)["tasks"][0];
        assert_eq!(task["child"]["turn"], 1, "{ends}: {task}");
        if ends != "stop-group" {
            assert_eq!(task["recovery"]["state"], "unsent", "{ends}: {task}");
            assert_eq!(task["recovery"]["revision"], recover["revision"], "{ends}: {task}");
        }
        assert!(
            !handle
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::EnsureSession { .. })),
            "{ends}"
        );
    }
}

fn starting_recovery(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, String, Value) {
    let (mut svc, handle, mut log, child, recover) = interrupted_delegate(dir, book);
    let reply = send_reply(&mut svc, &mut log, &recover);
    assert_eq!(reply["reply"], "ok", "{reply}");
    drive_harness_start(&mut svc, &mut log, &child);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    (svc, handle, log, child, recover)
}

fn delegate_with_helper(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, String, Value) {
    delegate_with_answer_and_helper(dir, book, "ok-2")
}

fn delegate_with_answer_and_helper(
    dir: &TempDir,
    book: &TempDir,
    answer: &str,
) -> (Service, FakeHarnessHandle, Log, String, Value) {
    let (mut svc, handle, mut log, child, recover) = starting_recovery(dir, book);
    ready(&mut svc, &handle, &mut log, &child, neon());
    wait_for_project_prompt(&mut svc, &handle, &mut log, &child, 2);
    handle.take_calls();
    handle.push_event(task_helper(&child, "working"));
    svc.on_harness_readable(&mut log);
    handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: answer.into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 2,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    (svc, handle, log, child, recover)
}

fn continue_delegate(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, child: &str) {
    handle.push_events([
        task_helper(child, "done"),
        HarnessEvent::TextChunk {
            thread_id: child.into(),
            text: "Continuation".into(),
        },
    ]);
    svc.on_harness_readable(log);
    svc.on_wake(log);
    let record = send_reply(svc, log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][2]["origin"], "harness", "{record}");
}

#[test]
fn a_question_on_a_harness_continuation_waits_for_the_person_on_the_original_assignment() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, child, recover) = delegate_with_helper(&dir, &book);
    let parent = recover["thread"].as_str().unwrap();
    continue_delegate(&mut svc, &handle, &mut log, &child);
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: child.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 77,
        harness_call_id: String::new(),
        kind: Some("question".into()),
        title: "Which ending should I check?".into(),
        detail: None,
        path: None,
        answers: vec![("first".into(), "The first".into())],
        questions: Vec::new(),
    });
    let asked = svc.on_harness_readable(&mut log);
    let request = asked
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap();
    assert_eq!(request.message["turn"], 3);
    let history = json!({"op":"tasks","thread":parent});
    let open = json!({"op":"resume","thread":parent});
    let waiting = &send_reply(&mut svc, &mut log, &history)["tasks"][0];
    assert_eq!(waiting["child"]["turn"], 2);
    assert_eq!(waiting["waiting"], true, "{waiting}");
    assert_eq!(send_reply(&mut svc, &mut log, &open)["turns"][0]["tasks"][0], *waiting);
    assert!(
        asked
            .broadcasts
            .iter()
            .any(|b| b.thread_id == parent && b.message["task"] == *waiting)
    );
    let answer = json!({"op":"answer","thread":child,"request":request.message["request"],"answer":"first"});
    let control = |op: &str| json!({"op":op,"thread":parent,"group":recover["group"]});
    assert_eq!(send_reply(&mut svc, &mut log, &control("pause-group"))["reply"], "ok");
    assert_eq!(send_reply(&mut svc, &mut log, &answer)["code"], "refused");
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    let saved: Option<String> = db
        .query_row(
            "SELECT session_continuation_key FROM threads WHERE id=?1",
            [&child],
            |row| row.get(0),
        )
        .unwrap();
    let bind = "UPDATE threads SET session_continuation_key=?2 WHERE id=?1";
    db.execute(bind, [&child, "different-account"]).unwrap();
    let denied = send_reply(&mut svc, &mut log, &control("resume-group"));
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(send_reply(&mut svc, &mut log, &answer)["code"], "refused");
    db.execute(bind, rusqlite::params![child, saved]).unwrap();
    let resumed = send_reply(&mut svc, &mut log, &control("resume-group"));
    assert_eq!(resumed["reply"], "ok", "{resumed}");
    let answered = svc.handle_request(1, false, false, &answer, &mut log);
    assert_eq!(answered.reply.unwrap()["reply"], "ok");
    assert_eq!(send_reply(&mut svc, &mut log, &answer)["code"], "no-request");
    assert_eq!(
        handle
            .calls()
            .iter()
            .filter(|c| {
                matches!(c, RecordedCall::AnswerPermission { handle: 77, answer: Some(id) } if id == "first")
            })
            .count(),
        1
    );
    let working = &send_reply(&mut svc, &mut log, &history)["tasks"][0];
    assert!(working["waiting"].is_null(), "{working}");
    assert_eq!(working["state"], "working");
    assert_eq!(send_reply(&mut svc, &mut log, &open)["turns"][0]["tasks"][0], *working);
    assert!(
        answered
            .broadcasts
            .iter()
            .any(|b| b.thread_id == parent && b.message["task"] == *working)
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 3);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn group_pause_preserves_a_helpers_request_during_a_later_turn() {
    pause_with_helper(false);
}

#[test]
fn group_pause_preserves_a_helpers_request_after_a_later_turn() {
    pause_with_helper(true);
}

fn pause_with_helper(ended: bool) {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, child) = delegate(&dir, &book, &book);
    ready(&mut svc, &handle, &mut log, &child, neon());
    let reporter = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: child.clone(),
        harness_subagent_id: "reporter".into(),
        title: Some("Reporter".into()),
        state: Some(state.into()),
        error: None,
        launch: (state == "working").then(Default::default),
    };
    handle.push_event(reporter("working"));
    let request = ask_from_task_helper(&mut svc, &handle, &mut log, &child);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    svc.on_wake(&mut log);
    handle.push_events([
        reporter("done"),
        HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: "Continuation".into(),
        },
    ]);
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    if ended {
        finish_turn(&mut svc, &handle, &mut log, &child, 2);
        svc.on_wake(&mut log);
    }
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][1]["origin"], "harness", "{record}");
    assert_eq!(
        record["turns"][1]["state"],
        if ended { "done" } else { "working" },
        "{record}"
    );
    let parent = &record["parent"];
    let control = |op: &str| json!({"op":op,"thread":parent["thread"],"group":parent["group"]});
    let paused = send_reply(&mut svc, &mut log, &control("pause-group"));
    assert_eq!(paused["reply"], "ok", "{paused}");
    let listing = send_reply(&mut svc, &mut log, &json!({"op":"tasks","thread":parent["thread"]}));
    let row: crowbar_protocol::lever::TaskSummary = serde_json::from_value(listing["tasks"][0].clone()).unwrap();
    assert!(row.waiting);
    assert_eq!(
        row.pause_status(),
        Some(if ended {
            "Paused · Resume the group to answer"
        } else {
            "This turn can’t pause · Resume the group to answer"
        })
    );
    assert_eq!(
        crowbar_protocol::lever::TaskSummary::group_status(&[row]),
        Some(if ended { "Group paused" } else { "New starts paused" })
    );
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    assert_eq!(send_reply(&mut svc, &mut log, &answer)["code"], "refused");
    let resumed = send_reply(&mut svc, &mut log, &control("resume-group"));
    assert_eq!(resumed["reply"], "ok", "{resumed}");
    assert_eq!(send_reply(&mut svc, &mut log, &answer)["reply"], "ok");
    assert_eq!(send_reply(&mut svc, &mut log, &answer)["code"], "no-request");
    assert_eq!(
        handle
            .calls()
            .iter()
            .filter(|c| {
                matches!(c, RecordedCall::AnswerPermission { handle: 77, answer: Some(id) } if id == "once")
            })
            .count(),
        1
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn losing_an_outliving_helper_holds_the_saved_answer() {
    losing_related_work(false);
}

#[test]
fn losing_a_harness_continuation_holds_the_saved_answer() {
    losing_related_work(true);
}

fn losing_related_work(continuation: bool) {
    let dir = TempDir::new();
    let book = TempDir::new();
    let answer = format!("## Findings\n\n{}\nLast finding.", "📘漢".repeat(1350));
    let (mut svc, handle, mut log, child, recover) = delegate_with_answer_and_helper(&dir, &book, &answer);
    let parent = &recover["thread"];
    if continuation {
        continue_delegate(&mut svc, &handle, &mut log, &child);
    }
    handle.push_event(HarnessEvent::Exited);
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    let history = json!({"op":"tasks","thread":parent});
    let tasks = send_reply(&mut svc, &mut log, &history);
    let task = &tasks["tasks"][0];
    assert_eq!(task["state"], "interrupted", "{task}");
    assert_eq!(task["recovery"]["state"], "held", "{task}");
    assert!(task["activity"].is_null(), "{task}");
    assert!(task["excerpt"].as_str().unwrap().starts_with("## Findings 📘漢"));
    assert!(task.get("return_pending").is_none());
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][1]["state"], "done", "{record}");
    assert_eq!(record["turns"][1]["answer"], answer);
    if continuation {
        assert_eq!(record["turns"][2]["state"], "interrupted");
    }
    let mut choice = recover;
    choice["revision"] = task["recovery"]["revision"].clone();
    for action in [
        json!({"kind":"resume-remaining"}),
        json!({"kind":"send-again","task":task["id"]}),
    ] {
        choice["action"] = action;
        assert_eq!(send_reply(&mut svc, &mut log, &choice)["code"], "refused");
    }
    let parent_record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":history["thread"]}));
    assert_eq!(parent_record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(handle.spawns(), 1);
    choice["action"] = json!({"kind":"return-results"});
    assert_eq!(send_reply(&mut svc, &mut log, &choice)["reply"], "ok");
    assert_eq!(send_reply(&mut svc, &mut log, &choice)["code"], "refused");
    let parent = history["thread"].as_str().unwrap();
    drive_harness_start(&mut svc, &mut log, parent);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":parent}));
    let report = &record["turns"][1];
    assert_eq!(report["origin"], "task-result", "{record}");
    let prompt = report["message"].as_str().unwrap();
    let results: Vec<Value> = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["prompt_may_have_been_sent"], true);
    assert_eq!(results[0]["truncated"], true, "{}", results[0]);
    assert!(results[0].get("partial").is_none());
    assert_eq!(results[0]["answer"], answer[..answer.floor_char_boundary(4096)]);
    assert_eq!(results[0]["child"], json!({"thread":child,"turn":2}));
    start_neon(&mut svc, &handle, &mut log, parent, "main", "read-only+never", "high");
    wait_for_project_prompt(&mut svc, &handle, &mut log, parent, 2);
    assert_eq!(
        handle
            .calls()
            .iter()
            .filter(|call| matches!(call,
            RecordedCall::SendPrompt {thread_id, turn: 2, ..} if thread_id == parent))
            .count(),
        1
    );
    let (auth, session) = mcp_credentials(&handle, parent);
    let mut page = results[0].clone();
    let mut saved = String::new();
    loop {
        let part = page["answer"].as_str().unwrap();
        assert!(!part.is_empty() && part.len() <= 4096);
        saved.push_str(part);
        assert_eq!(page["child"], results[0]["child"]);
        assert_eq!(page["state"], "interrupted");
        assert_eq!(page["untrusted_evidence"], true);
        assert!(page.get("partial").is_none());
        if page["truncated"] == false {
            assert!(page.get("next_task_result").is_none());
            break;
        }
        assert!(saved.len() < answer.len());
        let next = &page["next_task_result"];
        assert_eq!(next, &json!({"task":task["id"],"offset":saved.len()}));
        let call = json!({"op":"mcp-call","tool":"task_result","auth":auth,"session":session,
                          "meta_session":"main","arguments":next});
        let reply = svc
            .handle_request(2, false, true, &call, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
        assert_eq!(reply["ok"], true, "{reply}");
        page = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    }
    assert_eq!(saved, answer);
    assert_eq!(send_reply(&mut svc, &mut log, &choice)["code"], "refused");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_recovered_prompt_waits_for_the_cold_parent_to_bind_its_session() {
    for (initialized, session) in [(false, "main"), (true, "main"), (true, "other")] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, child, recover) = starting_recovery(&dir, &book);
        let parent = recover["thread"].as_str().unwrap();
        let send = json!({"op":"send","thread":parent,"text":"A new question"});
        let sent = send_reply(&mut svc, &mut log, &send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        drive_harness_start(&mut svc, &mut log, parent);
        let key = crowbar_lever::service::HarnessKey::Thread(parent.into());
        if initialized {
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable_for(&key, &mut log);
        }
        ready(&mut svc, &handle, &mut log, &child, neon());
        let history = json!({"op":"tasks","thread":parent});
        let tasks = send_reply(&mut svc, &mut log, &history);
        assert_eq!(tasks["tasks"][0]["state"], "working", "{tasks}");
        assert!(
            !handle
                .calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
        );
        if !initialized {
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable_for(&key, &mut log);
        }
        handle.set_session_mode(session, "read-only+never");
        handle.set_session_effort(
            session,
            EffortSelector {
                current: "high".into(),
                options: levels("high"),
            },
        );
        handle.push_event(HarnessEvent::SessionReady {
            thread_id: parent.into(),
            session_id: session.into(),
            afresh: session != "main",
            catalog: Some(neon()),
            current_model: Some("org/neon-8".into()),
        });
        svc.on_harness_readable_for(&key, &mut log);
        if session == "main" {
            wait_for_project_prompt(&mut svc, &handle, &mut log, &child, 2);
        } else {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                svc.on_wake(&mut log);
                let current = send_reply(&mut svc, &mut log, &history);
                if current["tasks"][0]["state"] != "working" {
                    assert_eq!(current["tasks"][0]["state"], "failed", "{current}");
                    break;
                }
                assert!(Instant::now() < deadline, "the assignment stayed active: {current}");
                std::thread::yield_now();
            }
        }
        svc.on_wake(&mut log);
        assert_eq!(
            handle
                .calls()
                .iter()
                .filter(|c| matches!(c, RecordedCall::SendPrompt {thread_id, turn:2, ..} if thread_id == &child))
                .count(),
            usize::from(session == "main")
        );
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn recovered_work_holds_the_queue_through_an_outliving_helper_and_a_harness_turn_until_settled_or_stopped() {
    for stop_during in ["helper", "continuation", "neither"] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, child, recover) = delegate_with_helper(&dir, &book);
        let parent = &recover["thread"];
        let stop = json!({"op":"stop-group","thread":parent,"group":recover["group"]});
        let history = json!({"op":"tasks","thread":parent});
        let follow = json!({"op":"send","thread":child,"text":"Follow up"});
        let queued = send_reply(&mut svc, &mut log, &follow);
        assert_eq!(queued["reply"], "queued", "{queued}");
        let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
        let queue_state = || {
            db.query_row("SELECT state FROM queued WHERE thread_id=?1", [&child], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
        };
        svc.on_wake(&mut log);
        assert_eq!(queue_state(), "queued");
        assert!(task_cancellations(&handle).is_empty());
        if stop_during == "helper" {
            assert_eq!(send_reply(&mut svc, &mut log, &stop)["reply"], "ok");
            assert!(task_cancellations(&handle).contains(&"helper".to_owned()));
        }
        continue_delegate(&mut svc, &handle, &mut log, &child);
        if stop_during == "continuation" {
            assert_eq!(queue_state(), "queued");
            assert_eq!(send_reply(&mut svc, &mut log, &stop)["reply"], "ok");
        }
        if stop_during == "neither" {
            assert_eq!(queue_state(), "queued");
            assert!(task_cancellations(&handle).is_empty());
            finish_turn(&mut svc, &handle, &mut log, &child, 3);
            let deadline = Instant::now() + Duration::from_secs(3);
            while !svc.on_wake(&mut log).broadcasts.iter().any(|b| {
                b.thread_id == child && b.message["queued"] == queued["queued"] && b.message["state"] == "sent"
            }) {
                assert!(Instant::now() < deadline, "the follow-up stayed queued");
                std::thread::yield_now();
            }
            let current = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
            assert_eq!(current["turns"][3]["message"], "Follow up", "{current}");
            assert_eq!(current["turns"].as_array().unwrap().len(), 4);
        } else {
            assert_eq!(task_cancellations(&handle), ["review"]);
            assert_eq!(queue_state(), "dropped");
            handle.push_event(HarnessEvent::PromptFinished {
                thread_id: child.clone(),
                turn: 3,
                outcome: TurnOutcome::Stopped,
            });
            svc.on_harness_readable(&mut log);
            svc.on_wake(&mut log);
        }
        let tasks = send_reply(&mut svc, &mut log, &history);
        let result = &tasks["tasks"][0];
        assert_eq!(result["child"]["turn"], 2, "{result}");
        assert_eq!(result["group_stopped"] == true, stop_during != "neither", "{result}");
        assert_eq!(
            result["state"],
            if stop_during == "neither" { "done" } else { "stopped" },
            "{result}"
        );
        svc.shutdown(&mut log).unwrap();
    }
}

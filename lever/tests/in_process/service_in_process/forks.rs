use super::*;
use rusqlite::Connection;
use serde_json::Value;

fn call(svc: &mut Service, log: &mut Log, request: Value) -> Value {
    svc.handle_request(1, false, false, &request, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 1))
}

fn seed(db: &Connection, cwd: &std::path::Path) {
    db.execute(
        "INSERT INTO threads(id,title,cwd,harness_instance,harness_name,mode,created_at,updated_at)
         VALUES ('t-source','Birds',?1,'fake','Fake','ask-first',1,1)",
        [cwd.to_str().unwrap()],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('t-source',1,'Name the bird','A heron','done',1,2),
                ('t-source',2,'Check again','Correction: an egret','done',3,4),
                ('t-source',3,'Next question','unfinished','working',5,NULL);",
    )
    .unwrap();
}

fn fork_request(key: &str) -> Value {
    json!({"op":"fork-thread","thread":"t-source","key":key})
}

fn branch(turn: u64, message: Value, key: &str) -> Value {
    let mut request = fork_request(key);
    request["point"] = json!({"turn":turn,"message":message});
    request
}

#[test]
fn a_late_copy_choice_cannot_overwrite_a_move_new_user_reservation_or_setup() {
    for change in ["move", "alias", "reservation", "setup", "write failure"] {
        let state = TempDir::new();
        let root = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
        let db = Connection::open(path).unwrap();
        let opened = call(&mut svc, &mut log, json!({"op":"open-project","path":root.0}));
        let project = opened["project"].as_str().unwrap();
        seed(&db, &root.0);
        db.execute("UPDATE threads SET project_id=?1,project_state='chosen'", [project])
            .unwrap();
        let forked = call(&mut svc, &mut log, fork_request("draft"));
        let thread = forked["thread"].as_str().unwrap();
        let prepared = call(
            &mut svc,
            &mut log,
            json!({"op":"create-project-copy","project":project,"key":"draft"}),
        );
        let copy = &prepared["copy"];
        let choice = json!({"op":"choose-fork-copy","thread":thread,"project":project,"copy":copy["id"]});
        assert!(svc.handle_request(1, false, false, &choice, &mut log).reply.is_none());
        let concurrent = svc.handle_request(2, false, false, &choice, &mut log);
        assert_eq!(concurrent.reply.unwrap()["code"], "project-error");
        let mut expected = root.0.clone();
        match change {
            "move" => {
                expected.push("Notes");
                std::fs::create_dir(&expected).unwrap();
                db.execute("UPDATE threads SET cwd=?1 WHERE id=?2", (expected.to_str(), thread))
                    .unwrap();
            }
            "alias" => {
                let alias = root.0.join("Reader");
                std::os::unix::fs::symlink(copy["working"]["path"].as_str().unwrap(), &alias).unwrap();
                db.execute("UPDATE threads SET cwd=?1 WHERE id='t-source'", [alias.to_str()])
                    .unwrap();
            }
            "reservation" => db
                .execute_batch(
                    "INSERT INTO launch_requests(caller,request_id,digest,preparing_copy)
                     SELECT '','reserved',zeroblob(32),id FROM project_copies;",
                )
                .unwrap(),
            "setup" => {
                let attempt = json!({"attempt":{"thread":"t-preparing","run":"run","action":"build","result":null}});
                db.execute("UPDATE project_copies SET setup=?1", [attempt.to_string()])
                    .unwrap();
            }
            _ => db
                .execute_batch(
                    "CREATE TRIGGER full BEFORE UPDATE ON thread_forks BEGIN SELECT RAISE(ABORT,'full'); END;",
                )
                .unwrap(),
        }
        let reply = project_reply(&mut svc, &mut log, 1);
        assert_eq!(reply["code"], "project-error", "{change} {reply}");
        let saved = call(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
        assert_eq!(saved["cwd"], json!(expected), "{change} {saved}");
        assert!(saved.get("copy_id").is_none() && saved["fork"].get("copy").is_none());
        let (proof, setup): (bool, bool) = db
            .query_row(
                "SELECT folder_fingerprint IS NOT NULL,setup IS NOT NULL FROM thread_forks,project_copies",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(!proof);
        assert_eq!(setup, change == "setup");
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn fork_and_branch_at_a_reply_keep_distinct_histories_and_receipts_across_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    seed(&db, &dir.0);
    let last = fork_request("recent");
    let first = branch(1, json!("reply"), "earlier");
    let latest = call(&mut svc, &mut log, last.clone());
    assert_eq!(latest["reply"], "forked", "{latest}");
    let earlier = call(&mut svc, &mut log, first.clone());
    assert_eq!(earlier["reply"], "forked", "{earlier}");
    assert_ne!(latest["thread"], earlier["thread"]);
    assert_eq!(handle.spawns(), 0);
    db.execute_batch(
        "UPDATE turns SET state='done', answer='third reply',ended_at=6 WHERE thread_id='t-source' AND turn_number=3",
    )
    .unwrap();
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    for (op, receipt, turn) in [(last, latest, 2), (first, earlier, 1)] {
        assert_eq!(call(&mut svc, &mut log, op), receipt);
        let thread = &receipt["thread"];
        let saved = call(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
        assert_eq!(saved["fork"]["thread"], "t-source");
        assert_eq!(saved["fork"]["point"], json!({"turn":turn,"message":"reply"}));
        assert_eq!(saved["turns"].as_array().unwrap().len(), turn);
        assert_eq!(saved["turns"][0]["answer"], "A heron");
        assert_eq!(saved.to_string().contains("an egret"), turn == 2);
        assert!(!saved.to_string().contains("third reply"));
        assert_eq!(saved["working"], false);
        assert!(saved.get("parent").is_none());
    }
    let conflict = call(&mut svc, &mut log, branch(2, json!("reply"), "earlier"));
    assert_eq!(conflict["reply"], "error");
    let list = call(&mut svc, &mut log, json!({"op":"list"}));
    assert_eq!(list["threads"].as_array().unwrap().len(), 3);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_branch_at_the_question_or_a_steer_ends_at_that_message_even_in_a_live_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    seed(&db, &dir.0);
    db.execute_batch(
        "UPDATE turns SET answer='Été later' WHERE turn_number=3;
         INSERT INTO steers(thread_id,seq,turn_number,text,at,created_at)
         VALUES('t-source',1,3,'first steer',5,7),('t-source',1,3,'later steer',5,8);",
    )
    .unwrap();
    for (message, key, answer, steers) in [
        (json!("message"), "before", "", 0),
        (json!({"steer":0}), "after", "Été", 1),
    ] {
        let receipt = call(&mut svc, &mut log, branch(3, message, key));
        assert_eq!(receipt["reply"], "forked", "{receipt}");
        let saved = call(&mut svc, &mut log, json!({"op":"resume","thread":receipt["thread"]}));
        let last = &saved["turns"][2];
        assert_eq!(last["message"], "Next question");
        assert_eq!(last["answer"].as_str().unwrap_or_default(), answer);
        assert_eq!(last["steered"].as_array().map_or(0, Vec::len), steers);
        assert!(!saved.to_string().contains("later"));
        assert_eq!(saved["working"], false);
        let again = call(
            &mut svc,
            &mut log,
            json!({"op":"fork-thread","thread":receipt["thread"],"key":format!("another-{key}")}),
        );
        assert_eq!(again["origin"]["point"]["turn"], 2, "{again}");
        let partial = call(
            &mut svc,
            &mut log,
            json!({"op":"fork-thread","thread":receipt["thread"],"key":format!("partial-{key}"),
            "point":{"turn":3,"message":"reply"}}),
        );
        assert_eq!(partial["reply"], "error");
    }
    for request in [
        branch(3, json!({"steer":2}), "absent"),
        branch(3, json!("reply"), "working"),
        branch(0, json!("reply"), "zero"),
        branch(u64::MAX, json!("reply"), "overflow"),
    ] {
        assert_eq!(call(&mut svc, &mut log, request)["reply"], "error");
    }
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn only_the_person_can_fork_a_saved_conversation_and_its_receipt_is_atomic() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    seed(&db, &dir.0);
    let request = fork_request("one");
    for person in [false, true] {
        for outcome in [
            svc.handle_thread_request(2, person, "t-source", &request, &mut log),
            svc.handle_request_from(3, person, false, None, &request, &mut log),
        ] {
            assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
            assert!(outcome.broadcasts.is_empty());
        }
    }
    assert_eq!(
        svc.handle_request(1, false, true, &request, &mut log).reply.unwrap()["code"],
        "unsupported"
    );
    db.execute_batch("CREATE TRIGGER full BEFORE INSERT ON thread_forks BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .unwrap();
    assert_eq!(call(&mut svc, &mut log, request.clone())["code"], "storage-error");
    db.execute_batch("DROP TRIGGER full; UPDATE turns SET state='stopped' WHERE turn_number<3;")
        .unwrap();
    let withheld = call(&mut svc, &mut log, request.clone());
    assert!(
        withheld["message"].as_str().unwrap().contains("completed reply"),
        "{withheld}"
    );
    let rows = call(&mut svc, &mut log, json!({"op":"list"}));
    assert_eq!(rows["threads"].as_array().unwrap().len(), 1);
    assert!(rows["threads"][0].get("last_reply").is_none());
    db.execute_batch(
        "UPDATE turns SET state='done' WHERE turn_number=1;
                      UPDATE threads SET archived=1 WHERE id='t-source';",
    )
    .unwrap();
    assert_eq!(call(&mut svc, &mut log, request.clone())["reply"], "error");
    db.execute_batch("UPDATE threads SET archived=0 WHERE id='t-source';")
        .unwrap();
    let saved = call(&mut svc, &mut log, request.clone());
    assert_eq!(saved["reply"], "forked");
    db.execute("DELETE FROM threads WHERE id=?1", [saved["thread"].as_str().unwrap()])
        .unwrap();
    assert_eq!(call(&mut svc, &mut log, request)["reply"], "error");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn the_first_send_hands_off_only_the_saved_conversation_and_discloses_omissions() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    seed(&db, &dir.0);
    db.execute(
        "UPDATE turns SET shares='[{\"kind\":\"clipboard\"}]',
         answer=?1 WHERE turn_number=1",
        [format!("A heron {}", "é".repeat(50_000))],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO acts(id,thread_id,turn_number,harness_call_id,kind,title,state,detail,seq)
         VALUES ('a-1','t-source',2,'a','tool','history','done','private tool payload',1);
         INSERT INTO notes(id,thread_id,turn_number,raw_json,plain_text,seq)
         VALUES ('n-1','t-source',2,'{}','private note',1);",
    )
    .unwrap();
    let forked = call(&mut svc, &mut log, fork_request("bounded"));
    let thread = forked["thread"].as_str().unwrap();
    let saved = call(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    for word in ["clipboard", "private tool payload", "private note", "Next question"] {
        assert!(!saved.to_string().contains(word));
    }
    db.execute_batch(
        "UPDATE turns SET state='done',answer='after the fork' WHERE thread_id='t-source' AND turn_number=3;
                      DELETE FROM threads WHERE id='t-source';",
    )
    .unwrap();
    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"continue"}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "separate", "ask-first");
    let (auth, session) = mcp_credentials(&handle, thread);
    let calls = handle.take_calls();
    let prompt = calls
        .iter()
        .find_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id,
                session_id,
                context: Some(context),
                text,
                ..
            } if thread_id == thread && session_id == "separate" && text == "continue" => Some(context),
            _ => None,
        })
        .unwrap();
    assert!(prompt.contains("independent thread"));
    assert!(prompt.contains("an egret"));
    assert!(prompt.contains("truncated") || prompt.contains("omitted"));
    let history = &prompt[prompt.find("<thread-history>").unwrap()..prompt.find("</thread-history>").unwrap() + 17];
    assert!(history.len() <= 64 * 1024);
    let read = svc
        .handle_request(
            2,
            false,
            true,
            &json!({"op":"mcp-call","auth":auth,"session":session,"tool":"read_thread",
                "arguments":{"turn":1,"max_chars":7}}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(read["ok"], true, "{read}");
    let page: Value = serde_json::from_str(read["text"].as_str().unwrap()).unwrap();
    assert_eq!(page["thread_id"], thread);
    assert_eq!(page["turns"][0]["answer"], "A heron");
    assert_eq!(page["next_text_offset"], 7);
    for word in [
        "A heron",
        "clipboard",
        "private tool payload",
        "private note",
        "Next question",
        "after the fork",
    ] {
        assert!(!history.contains(word));
    }
}

#[test]
fn a_live_fork_keeps_the_request_and_queue_with_the_source_and_stop_leaves_the_fork_running() {
    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc, handle, mut log, _) = build_service(&dir, caps, None);
    let start = call(&mut svc, &mut log, json!({"op":"send","text":"Birds"}));
    let source = start["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, source, "original", "ask-first");
    let request = json!({"op":"fork-thread","thread":source,"key":"during"});
    let unavailable = call(&mut svc, &mut log, request.clone());
    assert!(unavailable["message"].as_str().unwrap().contains("completed reply"));
    handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: source.into(),
            text: "Initial answer".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: source.into(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);
    let live = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":source,"text":"Still working"}),
    );
    assert_eq!(live["turn"], 2, "{live}");
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: source.into(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 1,
        harness_call_id: "permission".into(),
        kind: None,
        title: "Read the book?".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow".into())],
        questions: vec![],
    });
    svc.on_harness_readable(&mut log);
    let queued = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":source,"text":"Queued words"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let forked = call(&mut svc, &mut log, request);
    let thread = forked["thread"].as_str().unwrap();
    let original = call(&mut svc, &mut log, json!({"op":"resume","thread":source}));
    assert_eq!(original["working"], true);
    assert_eq!(original["turns"][1]["requests"][0]["state"], "waiting");
    assert_eq!(original["turns"][1]["queued"][0]["text"], "Queued words");
    let child = call(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(child["turns"].as_array().unwrap().len(), 1);
    assert!(!child.to_string().contains("Queued words"));
    assert!(!child.to_string().contains("Read the book?"));
    assert_eq!(handle.spawns(), 1);
    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"Try this"}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "separate", "ask-first");
    let stopped = call(&mut svc, &mut log, json!({"op":"stop","thread":source}));
    assert_eq!(stopped["reply"], "ok");
    handle.push_events([
        HarnessEvent::PromptFinished {
            thread_id: source.into(),
            turn: 2,
            outcome: TurnOutcome::Stopped,
        },
        HarnessEvent::TextChunk {
            thread_id: thread.into(),
            text: "Independent answer".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.into(),
            turn: 2,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);
    let finished = call(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(finished["turns"][1]["answer"], "Independent answer", "{finished}");
    assert_eq!(finished["turns"][1]["state"], "done");
}

#[test]
fn failed_ownership_lookup_skips_native_fork_and_falls_back_to_handoff() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let start = call(&mut svc, &mut log, json!({"op":"send","text":"Birds"}));
    let source = start["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &source, "original", "ask-first");
    handle.push_events([
        HarnessEvent::TurnBound {
            thread_id: source.clone(),
            turn: 1,
            reference: "turn-1".into(),
        },
        HarnessEvent::TextChunk {
            thread_id: source.clone(),
            text: "Initial answer".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: source.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    svc.on_harness_readable(&mut log);

    let ok_child = call(
        &mut svc,
        &mut log,
        json!({"op":"fork-thread","thread":source,"key":"ok"}),
    )["thread"]
        .as_str()
        .unwrap()
        .to_string();
    let fallback_child = call(
        &mut svc,
        &mut log,
        json!({"op":"fork-thread","thread":source,"key":"fallback"}),
    )["thread"]
        .as_str()
        .unwrap()
        .to_string();

    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":ok_child,"text":"Try native"}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);

    handle.push_events([
        HarnessEvent::CheckForkDiscard {
            thread_id: ok_child.clone(),
            session_id: "original".into(),
        },
        HarnessEvent::CheckForkDiscard {
            thread_id: ok_child.clone(),
            session_id: "fresh-orphan".into(),
        },
    ]);
    svc.on_harness_readable(&mut log);
    let calls = handle.calls();
    assert!(calls.contains(&RecordedCall::ResolveForkDiscard {
        session_id: "original".into(),
        allowed: false,
    }));
    assert!(calls.contains(&RecordedCall::ResolveForkDiscard {
        session_id: "fresh-orphan".into(),
        allowed: true,
    }));

    let db = Connection::open(path).unwrap();
    let ignored_schema: String = db
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='ignored_sessions'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute_batch("DROP TABLE ignored_sessions;").unwrap();

    handle.push_event(HarnessEvent::CheckForkDiscard {
        thread_id: ok_child.clone(),
        session_id: "fresh-orphan-after-error".into(),
    });
    svc.on_harness_readable(&mut log);
    assert!(!handle.calls().iter().any(|call| matches!(
        call,
        RecordedCall::ResolveForkDiscard { session_id, .. } if session_id == "fresh-orphan-after-error"
    )));

    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":fallback_child,"text":"Follow up"}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);

    db.execute_batch(&ignored_schema).unwrap();
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: fallback_child.clone(),
        session_id: "fresh-fallback".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::ModeSet {
        thread_id: fallback_child.clone(),
        turn: Some(2),
    });
    svc.on_harness_readable(&mut log);
    let calls = handle.calls();
    assert!(
        calls.iter().any(|call| matches!(
            call,
            RecordedCall::SendPrompt {
                thread_id,
                context: Some(context),
                text,
                ..
            } if thread_id == &fallback_child
                && text == "Follow up"
                && context.contains("<thread-history>")
                && context.contains("Birds")
                && context.contains("Initial answer")
        )),
        "{calls:?}"
    );
}

#[test]
fn a_fork_whose_history_cannot_be_read_says_that_and_blames_no_program() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    seed(&db, &dir.0);
    let forked = call(&mut svc, &mut log, fork_request("unreadable"));
    let thread = forked["thread"].as_str().unwrap();
    db.execute(
        "UPDATE turns SET created_at='unreadable' WHERE thread_id=?1 AND turn_number=1",
        [thread],
    )
    .unwrap();
    let send = json!({"op":"send","thread":thread,"text":"Go on"});
    let outcome = svc.handle_request(1, false, false, &send, &mut log);
    let mut said = outcome.broadcasts.iter().map(|sent| &sent.message);
    let failed = said.find(|event| event["event"] == "failed").unwrap();
    assert_eq!(
        failed["message"],
        "Lever could not read the saved fork history. No message was sent."
    );
    assert!(failed.get("failure").is_none(), "{failed}");
}

#[test]
fn command_lookup_stopping_during_a_fork_open_keeps_the_session_for_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    seed(&db, &dir.0);
    let forked = call(&mut svc, &mut log, fork_request("read"));
    let thread = forked["thread"].as_str().unwrap();
    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"Read /tmp first"}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "separate", "ask-first");
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let stopped = call(&mut svc, &mut log, json!({"op":"stop","thread":thread}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"Continue"}),
    );
    assert_eq!(sent["turn"], 4, "{sent}");
    assert!(
        handle.calls().iter().any(|call| matches!(
            call, RecordedCall::SendPrompt { context: Some(history), turn: 4, .. } if history.contains("an egret")
        )),
        "{:?}",
        handle.calls()
    );
    finish_turn(&mut svc, &handle, &mut log, thread, 4);
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"What next?"}),
    );
    assert_eq!(sent["turn"], 5, "{sent}");
    drive_harness_start(&mut svc, &mut log, thread);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(
        handle.calls().iter().any(|call| matches!(
            call, RecordedCall::EnsureSession { existing_session_id: Some(id), .. } if id == "separate"
        )),
        "{:?}",
        handle.calls()
    );
}

#[test]
fn command_lookup_queued_quotes_keep_their_history_after_restart_and_retry() {
    let dir = TempDir::new();
    let mut caps = full_capabilities();
    caps.supports_steering = false;
    let (mut svc, handle, mut log, path) = build_service(&dir, caps, None);
    let db = Connection::open(path).unwrap();
    seed(&db, &dir.0);
    let forked = call(&mut svc, &mut log, fork_request("queue"));
    let thread = forked["thread"].as_str().unwrap();
    let report = || HarnessEvent::Commands {
        thread_id: Some(thread.into()),
        commands: vec![HarnessCommand {
            kind: Default::default(),
            name: "review".into(),
            description: "Review".into(),
            hint: None,
        }],
    };
    let sent = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"/review"}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "separate", "ask-first");
    handle.push_event(report());
    svc.on_harness_readable(&mut log);
    let message = "> Résumé\n\nPlease /review\n\nGo on";
    let queued = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":message,"has_quotes":true}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    finish_turn(&mut svc, &handle, &mut log, thread, 3);
    let check = |svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, expected| {
        wait_for_project_prompt(svc, handle, log, thread, expected);
        assert!(
            handle.calls().iter().any(|call| matches!(call,
                RecordedCall::SendPrompt { turn, text, context: Some(history), .. }
                    if *turn == expected && text == message && history.contains("an egret")
            )),
            "{:?}",
            handle.calls()
        );
    };
    check(&mut svc, &handle, &mut log, 4);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.into(),
        turn: 4,
        outcome: TurnOutcome::Failed("Not available".into()),
    });
    svc.on_harness_readable(&mut log);
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let retried = call(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"retry":{"turn":4,"repeat":true}}),
    );
    assert_eq!(retried["turn"], 5, "{retried}");
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "separate", "ask-first");
    handle.push_event(report());
    svc.on_harness_readable(&mut log);
    check(&mut svc, &handle, &mut log, 5);
}

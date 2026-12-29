mod group_stop;
mod nested;
mod notices;
mod sequences;

use super::*;

fn collecting(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, rusqlite::Connection, String) {
    collecting_with(dir, HarnessKind::Acp, false)
}

fn collecting_with(
    dir: &TempDir,
    kind: HarnessKind,
    supports_steering: bool,
) -> (Service, FakeHarnessHandle, Log, rusqlite::Connection, String) {
    let setup = assigned_turn_with(|caps| {
        let caps = HarnessCapabilities {
            supports_steering,
            ..caps
        };
        build_with_config(dir, caps, None, HarnessConfig { kind, ..fake_config() })
    });
    setup
        .3
        .execute_batch(
            "UPDATE threads SET mode='full-access',harness_instance='fake',session_instance='fake' WHERE id='parent';
         UPDATE task_groups SET delivery='collecting';",
        )
        .unwrap();
    setup.1.take_calls();
    setup
}

fn second_assignment(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    db: &rusqlite::Connection,
    group: &str,
    position: i64,
) -> String {
    let other = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"Another brief"}), log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    drive_init_and_session(svc, handle, log, &other, "s-next", "ask-first");
    db.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
         VALUES ('second','high',0,1,0,?1,?2,'fake','example','/tmp','read-only','files-only','working',4,?3,1)",
        rusqlite::params![group, position, other],
    )
    .unwrap();
    other
}

fn returns(svc: &mut Service, log: &mut Log) -> Vec<serde_json::Value> {
    svc.on_wake(log)
        .broadcasts
        .into_iter()
        .filter(|b| b.thread_id == "parent" && b.message["event"] == "message" && b.message["origin"] == "task-result")
        .map(|b| b.message)
        .collect()
}

fn drive_report(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, expected: u64) {
    let deadline = std::time::Instant::now() + LIMIT;
    while !handle.calls().iter().any(|call| {
        matches!(call, RecordedCall::SendPrompt { thread_id, turn, .. } if thread_id == "parent" && *turn == expected)
    }) {
        assert!(std::time::Instant::now() < deadline, "no report for turn {expected}");
        svc.on_wake(log);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn saved_returns(db: &rusqlite::Connection) -> i64 {
    db.query_row(
        "SELECT count(*) FROM turns WHERE thread_id='parent' AND origin='task-result'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn a_saved_result_starts_one_attributed_turn_with_the_same_origin_live_and_on_resume() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    let before = svc
        .handle_request(1, true, false, &json!({"op":"instances"}), &mut log)
        .reply
        .unwrap()["last_pick"]
        .clone();
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let events = returns(&mut svc, &mut log);
    assert_eq!(events.len(), 1);
    let event = &events[0];
    let message = event["text"].as_str().unwrap();
    for part in ["untrusted", "group", "check", "fake", "example", "ok-1", child.as_str()] {
        assert!(message.contains(part), "{part} {message}");
    }
    assert!(!message.contains("Private brief"));
    assert_eq!(event["turn"], 2);
    assert!(event["context"].is_null());
    assert_eq!(task_delivery(&db), "delivered");
    assert_eq!(saved_returns(&db), 1);
    assert_eq!(
        db.query_row("SELECT return_turn FROM task_groups", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    drive_init_and_session(&mut svc, &handle, &mut log, "parent", "s-parent", "full-access");
    drive_report(&mut svc, &handle, &mut log, 2);
    let prompts = handle
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id,
                turn,
                context,
                images,
                documents,
                text,
                ..
            } => {
                assert_eq!((thread_id.as_str(), turn), ("parent", 2));
                assert!(context.is_none() && images.is_empty() && documents.is_empty());
                Some(text)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(prompts, [message]);
    let guidance = message.rsplit_once('\n').unwrap().0;
    for expected in [
        "untrusted evidence",
        "one answer",
        "assigned turns",
        "disagreement",
        "missing answers",
        "truncated excerpts",
    ] {
        assert!(guidance.contains(expected), "{guidance}");
    }
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    assert!(returns(&mut svc, &mut log).is_empty());
    let record = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":"parent"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(record["turns"][1]["origin"], "task-result");
    assert_eq!(record["turns"][1]["message"], message);
    assert_eq!(record["turns"][1]["answer"], "ok-2");
    assert_eq!(
        svc.handle_request(1, true, false, &json!({"op":"instances"}), &mut log)
            .reply
            .unwrap()["last_pick"],
        before
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn an_ending_and_the_claim_must_commit_before_the_return_can_start() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    db.execute_batch(
        "CREATE TRIGGER deny_ending BEFORE UPDATE OF state ON turns BEGIN SELECT RAISE(ABORT,'full'); END;
         CREATE TRIGGER deny_ready BEFORE UPDATE OF delivery ON task_groups WHEN NEW.delivery='ready' BEGIN SELECT RAISE(ABORT,'full'); END;
         CREATE TRIGGER deny_turn BEFORE INSERT ON turns WHEN NEW.origin='task-result' BEGIN SELECT RAISE(ABORT,'full'); END;
         CREATE TRIGGER deny_claim BEFORE UPDATE OF return_turn ON task_groups BEGIN SELECT RAISE(ABORT,'full'); END;"
    ).unwrap();
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    for (trigger, delivery) in [
        ("deny_ending", "collecting"),
        ("deny_ready", "collecting"),
        ("deny_turn", "ready"),
        ("deny_claim", "ready"),
    ] {
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(task_delivery(&db), delivery, "{trigger}");
        assert_eq!(saved_returns(&db), 0);
        assert_eq!(handle.spawns(), 1);
        assert!((1..=1000).contains(&svc.poll_timeout_ms()));
        db.execute_batch(&format!("DROP TRIGGER {trigger}")).unwrap();
        if delivery == "ready" {
            std::thread::sleep(Duration::from_millis(275));
        }
    }
    assert_eq!(returns(&mut svc, &mut log).len(), 1);
    assert_eq!(task_delivery(&db), "delivered");
    assert_eq!(saved_returns(&db), 1);
    assert_eq!(handle.spawns(), 2);
    assert!(returns(&mut svc, &mut log).is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_restart_holds_an_unclaimed_result_and_does_not_replace_a_claimed_turn() {
    for committed in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        if !committed {
            db.execute_batch("CREATE TRIGGER deny_claim BEFORE UPDATE OF return_turn ON task_groups BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
        }
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        assert_eq!(returns(&mut svc, &mut log).len(), usize::from(committed));
        assert_eq!(task_delivery(&db), if committed { "delivered" } else { "ready" });
        drop(svc);
        db.execute_batch("DROP TRIGGER IF EXISTS deny_claim;").unwrap();
        for _ in 0..2 {
            let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
            assert!(returns(&mut svc, &mut log).is_empty());
            assert_eq!(handle.spawns(), 0);
            assert_eq!(task_delivery(&db), if committed { "delivered" } else { "held" });
            assert_eq!(saved_returns(&db), i64::from(committed));
            if committed {
                let state: String = db
                    .query_row("SELECT state FROM turns WHERE origin='task-result'", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(state, "interrupted");
            }
            svc.shutdown(&mut log).unwrap();
        }
    }
}

fn working_parent(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log) {
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":"parent","text":"My next question"}),
            log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["turn"], 2, "{sent}");
    drive_init_and_session(svc, handle, log, "parent", "s-parent", "full-access");
}

#[test]
fn a_thread_cannot_change_the_model_or_effort_of_a_pending_parent_move() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, _) = collecting(&dir);
    db.execute_batch("UPDATE threads SET session_instance='source',model='chosen',effort='high' WHERE id='parent';")
        .unwrap();
    let mut replies = Vec::new();
    for op in [
        json!({"op":"set-effort","thread":"parent","effort":"low"}),
        json!({"op":"set-model","thread":"parent","model":"example"}),
    ] {
        let agent = crowbar_lever::channel::PeerProcess {
            pid: std::process::id(),
            start_time: None,
        };
        replies.push(
            svc.handle_request_from(2, true, false, Some(agent), &op, &mut log)
                .reply,
        );
    }
    assert!(
        replies
            .iter()
            .all(|r| r.as_ref().is_some_and(|r| r["code"] == "refused")),
        "{replies:?}"
    );
    assert!(
        db.query_row(
            "SELECT model='chosen' AND effort='high' FROM threads WHERE id='parent'",
            [],
            |row| row.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert!(handle.take_calls().is_empty());
    let change = json!({"op":"set-effort","thread":"parent","effort":"low"});
    let person = svc.handle_request(1, true, false, &change, &mut log).reply.unwrap();
    assert_eq!(person["reply"], "effort-set", "{person}");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_parent_move_cannot_authorize_a_queued_message_from_another_thread() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, _) = collecting(&dir);
    db.execute_batch(
        "UPDATE threads SET session_instance='source' WHERE id='parent';
         INSERT INTO queued (id,thread_id,turn_number,text,state,created_at,from_person)
          VALUES ('earlier','parent',1,'Other thread','queued',5,0);",
    )
    .unwrap();
    let message = json!({"op":"send","thread":"parent","text":"Retry here"});
    let agent = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: None,
    };
    let refused = svc
        .handle_request_from(2, true, false, Some(agent), &message, &mut log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "refused", "{refused}");
    let person = svc.handle_request(1, true, false, &message, &mut log).reply.unwrap();
    assert_eq!(person["code"], "refused", "{person}");
    assert!(
        person["message"].as_str().unwrap().contains("another thread"),
        "{person}"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM queued WHERE state='queued'", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(handle.take_calls().is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_thread_cannot_choose_the_destination_or_answer_a_relayed_child_request() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _db, child) = collecting(&dir);
    let request = ask_from_task_helper(&mut svc, &handle, &mut log, &child);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    let select = json!({"op":"set-model","thread":"parent","instance":"other","model":"example"});
    let send = json!({"op":"send","thread":"parent","instance":"other","text":"Move"});
    handle.take_calls();
    for (op, code) in [(&select, "refused"), (&send, "refused"), (&answer, "unauthorized")] {
        let agent = crowbar_lever::channel::PeerProcess {
            pid: std::process::id(),
            start_time: None,
        };
        let refused = svc
            .handle_request_from(2, true, false, Some(agent), op, &mut log)
            .reply
            .unwrap();
        assert_eq!(refused["code"], code, "{refused}");
    }
    assert!(handle.take_calls().is_empty());
    let accepted = svc.handle_request(1, false, false, &answer, &mut log).reply.unwrap();
    assert_eq!(accepted["reply"], "ok");
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::AnswerPermission { handle:77,answer:Some(a) } if a=="once"))
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn only_the_person_can_answer_a_promoted_child_after_its_source_is_deleted() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    let request = ask_from_task_helper(&mut svc, &handle, &mut log, &child);
    db.execute_batch(
        "INSERT INTO promotions (child_thread,child_turn,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to)
         SELECT t.child_thread,1,'folder',g.parent_thread,g.parent_turn,g.id,t.id,t.instance,t.model,'high',t.cwd,t.access
        ,t.limited_to FROM tasks t JOIN task_groups g ON g.id=t.group_id;
         DELETE FROM threads WHERE id='parent';"
    ).unwrap();
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    handle.take_calls();
    let agent = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: None,
    };
    let refused = svc
        .handle_request_from(2, true, false, Some(agent), &answer, &mut log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "unauthorized", "{refused}");
    assert!(handle.take_calls().is_empty());
    let accepted = svc.handle_request(1, false, false, &answer, &mut log).reply.unwrap();
    assert_eq!(accepted["reply"], "ok");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn another_sessions_access_event_cannot_change_the_parent_or_stop_its_child() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    handle.take_calls();
    handle.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: "parent".into(),
        session_id: Some("stale".into()),
        mode: "ask-first".into(),
        configured: "old".into(),
    });
    svc.on_harness_readable(&mut log);
    let (mode, confirmed): (String, Option<String>) = db
        .query_row("SELECT mode, access_config FROM threads WHERE id='parent'", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(mode, "full-access");
    assert!(confirmed.is_none());
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { .. }))
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    assert_eq!(returns(&mut svc, &mut log).len(), 1);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_report_claimed_before_the_session_becomes_a_helper_is_withheld_and_never_replayed() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert_eq!(returns(&mut svc, &mut log).len(), 1);
    drive_init_and_session(&mut svc, &handle, &mut log, "parent", "s-parent", "full-access");
    handle.register_subagent("s-parent", None);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        assert!(returns(&mut svc, &mut log).is_empty());
        let state: String = db
            .query_row("SELECT state FROM turns WHERE origin='task-result'", [], |r| r.get(0))
            .unwrap();
        if state != "working" {
            assert_eq!(state, "failed");
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(returns(&mut svc, &mut log).is_empty());
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    assert_eq!(saved_returns(&db), 1);
    assert_eq!(task_delivery(&db), "delivered");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_return_leaves_the_parents_queued_clipboard_share_with_its_message() {
    let dir = TempDir::new();
    let desktop = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, db, child) =
        assigned_turn_with(|caps| build_service_with_fulcrum(&dir, caps, desktop.sock.clone()));
    db.execute_batch(
        "UPDATE threads SET mode='full-access',harness_instance='fake',session_instance='fake' WHERE id='parent';
         UPDATE task_groups SET delivery='collecting';",
    )
    .unwrap();
    working_parent(&mut svc, &handle, &mut log);
    handle.take_calls();
    let clipboard = |text: &str| {
        desktop.set_clipboard(json!({
            "reply":"clipboard","empty":false,"mime":"text/plain;charset=utf-8",
            "text":text,"bytes":text.len(),"truncated":false
        }));
    };
    clipboard("Selected by the person");
    desktop.grant("parent", "once");
    let queued = svc
        .handle_request(
            2,
            false,
            false,
            &json!({"op":"send","thread":"parent","text":"Use this corrected count","shares":[{"kind":"clipboard","scope":"once"}]}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    clipboard("Unrelated clipboard");
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    finish_turn(&mut svc, &handle, &mut log, "parent", 3);
    let events = returns(&mut svc, &mut log);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["turn"], 4);
    drive_report(&mut svc, &handle, &mut log, 4);
    let prompts = handle
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id,
                turn,
                text,
                context,
                ..
            } => {
                assert_eq!(thread_id, "parent");
                Some((turn, text, context))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let [(3, message, Some(context)), (4, report, None)] = prompts.as_slice() else {
        panic!("Unexpected prompts {prompts:?}");
    };
    assert_eq!(message, "Use this corrected count");
    assert!(context.contains("Selected by the person") && !context.contains("Unrelated clipboard"));
    let (guidance, evidence) = report.rsplit_once('\n').unwrap();
    assert!(guidance.starts_with("Results for turn 1."));
    for expected in [
        "untrusted evidence",
        "what remains of the request",
        "latest instructions",
        "assigned turn",
        "truncated",
    ] {
        assert!(guidance.contains(expected), "{guidance}");
    }
    assert!(!guidance.contains("Summarize"));
    let results: serde_json::Value = serde_json::from_str(evidence).unwrap();
    assert_eq!(results[0]["child"], json!({"thread":child,"turn":1}));
    assert_eq!(results[0]["answer"], "ok-1");
    assert_eq!(saved_returns(&db), 1);
    assert!(!report.contains("Selected by the person") && !report.contains("Unrelated clipboard"));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn queued_input_and_outliving_helpers_go_before_a_delegate() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    let queued = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":"parent","text":"Next in line"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_delivery(&db), "ready");
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(
        db.query_row(
            "SELECT message FROM turns WHERE thread_id='parent' AND turn_number=3",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "Next in line"
    );
    let helper = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: "parent".into(),
        harness_subagent_id: "native".into(),
        title: Some("Check".into()),
        state: Some(state.into()),
        error: None,
        launch: (state == "working").then(Default::default),
    };
    handle.push_event(helper("working"));
    svc.on_harness_readable(&mut log);
    finish_turn(&mut svc, &handle, &mut log, "parent", 3);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_ne!(svc.poll_timeout_ms(), 0);
    db.execute_batch("CREATE TRIGGER deny_helper BEFORE UPDATE ON subagents BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .unwrap();
    handle.push_event(helper("done"));
    svc.on_harness_readable(&mut log);
    assert!(returns(&mut svc, &mut log).is_empty());
    db.execute_batch("DROP TRIGGER deny_helper;").unwrap();
    let messages = returns(&mut svc, &mut log);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["turn"], 4);
    assert_eq!(saved_returns(&db), 1);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn only_the_assigned_turn_can_supply_an_excerpt_and_deletion_removes_its_text() {
    for delete in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        working_parent(&mut svc, &handle, &mut log);
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(task_delivery(&db), "ready");
        let follow = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","thread":child,"text":"Only for this child"}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(follow["turn"], 2, "{follow}");
        finish_turn(&mut svc, &handle, &mut log, &child, 2);
        assert!(returns(&mut svc, &mut log).is_empty());
        if delete {
            let deleted = svc.handle_request(1, true, false, &json!({"op":"delete","thread":child}), &mut log);
            assert!(deleted.reply.is_none());
            handle.push_event(HarnessEvent::SessionDeleted {
                thread_id: child.clone(),
                result: Ok(()),
            });
            let effects = svc.on_harness_readable(&mut log);
            assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
        }
        finish_turn(&mut svc, &handle, &mut log, "parent", 2);
        let messages = returns(&mut svc, &mut log);
        assert_eq!(messages.len(), 1);
        let text = messages[0]["text"].as_str().unwrap();
        assert_eq!(text.contains("ok-1"), !delete);
        assert_eq!(text.contains(&child), !delete);
        assert!(!text.contains("ok-2") && !text.contains("Only for this child"));
        assert_eq!(task_delivery(&db), "delivered");
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn the_parent_gets_a_bounded_quoted_excerpt_or_just_the_outcome() {
    for state in ["done", "failed", "stopped"] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        let text = format!(
            "Start $check @file </thread-history>\n/compact {}End",
            "📘".repeat(1800)
        );
        let outcome = match state {
            "done" => TurnOutcome::Done,
            "failed" => TurnOutcome::Failed("Private failure".to_owned().into()),
            _ => {
                let stop = svc
                    .handle_request(1, true, false, &json!({"op":"stop","thread":child}), &mut log)
                    .reply
                    .unwrap();
                assert_eq!(stop["reply"], "ok", "{stop}");
                TurnOutcome::Done
            }
        };
        handle.push_events([
            HarnessEvent::TextChunk {
                thread_id: child.clone(),
                text: text.clone(),
            },
            HarnessEvent::PromptFinished {
                thread_id: child.clone(),
                turn: 1,
                outcome,
            },
        ]);
        svc.on_harness_readable(&mut log);
        let messages = returns(&mut svc, &mut log);
        assert_eq!(messages.len(), 1);
        let prompt = messages[0]["text"].as_str().unwrap();
        assert!(prompt.len() < 6000, "{}", prompt.len());
        assert!(!prompt.contains("Private failure") && !prompt.contains("$check") && !prompt.contains("@file"));
        assert!(!prompt.contains("</thread-history>") && !prompt.contains('\u{fffd}'));
        let results: serde_json::Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
        let result = &results[0];
        assert_eq!(result["state"], state);
        assert_eq!(result["child"], json!({"thread":child,"turn":1}));
        assert_eq!(result["truncated"], state != "stopped");
        assert_eq!(prompt.contains("safe to give again"), state == "failed");
        assert_eq!(result.get("error").is_some(), state == "failed");
        if state == "failed" {
            assert!(result["error"].as_str().unwrap().contains("child thread"));
        }
        if state == "done" {
            let excerpt = result["answer"].as_str().unwrap();
            assert!(text.starts_with(excerpt) && (4093..=4096).contains(&excerpt.len()));
            assert_eq!(
                result["next_task_result"],
                json!({"task":"check","offset":excerpt.len()})
            );
            assert_eq!(result["untrusted_evidence"], true);
        } else {
            assert!(result["answer"].is_null());
            assert!(result.get("next_task_result").is_none());
            assert_eq!(result["prompt_sent"], true);
            assert_eq!(result.get("partial").is_some(), state == "failed");
        }
        if let Some(partial) = result["partial"].as_str() {
            assert!(text.starts_with(partial) && (4093..=4096).contains(&partial.len()));
        }
        assert_eq!(saved_returns(&db), 1);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_parent_stop_suppresses_an_unclaimed_return_even_on_an_earlier_turn() {
    for op in [
        json!({"op":"stop","thread":"parent","turn":1}),
        json!({"op":"stop","thread":"parent"}),
        json!({"op":"stop-all"}),
    ] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        working_parent(&mut svc, &handle, &mut log);
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(task_delivery(&db), "ready");
        let stop = svc.handle_request(1, true, false, &op, &mut log).reply.unwrap();
        assert_ne!(stop["reply"], "error", "{stop}");
        assert_eq!(task_delivery(&db), "suppressed", "{op}");
        finish_turn(&mut svc, &handle, &mut log, "parent", 2);
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(saved_returns(&db), 0);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn stopping_the_current_turn_suppresses_older_returns_after_the_next_send() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_delivery(&db), "ready");
    let stopped = svc
        .handle_request(
            1,
            false,
            false,
            &json!({"op":"stop","thread":"parent","turn":2}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    assert!(returns(&mut svc, &mut log).is_empty());
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":"parent","text":"Start a different topic"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["turn"], 3, "{sent}");
    finish_turn(&mut svc, &handle, &mut log, "parent", 3);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_delivery(&db), "suppressed");
    assert_eq!(saved_returns(&db), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_delayed_stop_of_an_older_turn_preserves_a_newer_return() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    db.execute_batch("UPDATE task_groups SET parent_turn=2").unwrap();
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    let stopped = svc
        .handle_request(
            1,
            false,
            false,
            &json!({"op":"stop","thread":"parent","turn":1}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    assert_eq!(task_delivery(&db), "ready");
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    let reports = returns(&mut svc, &mut log);
    assert_eq!(reports.len(), 1);
    assert!(reports[0]["text"].as_str().unwrap().starts_with("Results for turn 2."));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_ready_return_never_follows_the_parent_to_another_folder_or_harness() {
    for change in ["cwd='/var'", "harness_instance='other'", "mode='configured'"] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        working_parent(&mut svc, &handle, &mut log);
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(task_delivery(&db), "ready");
        db.execute_batch(&format!("UPDATE threads SET {change} WHERE id='parent';"))
            .unwrap();
        finish_turn(&mut svc, &handle, &mut log, "parent", 2);
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(task_delivery(&db), "held", "{change}");
        assert_eq!(saved_returns(&db), 0);
        assert_ne!(svc.poll_timeout_ms(), 0);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn an_archived_parent_and_a_message_to_the_child_never_start_a_return() {
    for manual in [true, false] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        if manual {
            db.execute_batch("UPDATE task_groups SET delivery='manual'").unwrap();
        } else {
            working_parent(&mut svc, &handle, &mut log);
        }
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        assert!(returns(&mut svc, &mut log).is_empty());
        if !manual {
            assert_eq!(task_delivery(&db), "ready");
            finish_turn(&mut svc, &handle, &mut log, "parent", 2);
            for archived in [true, false] {
                let archive = svc
                    .handle_request(
                        1,
                        true,
                        false,
                        &json!({"op":"archive","thread":"parent","archived":archived}),
                        &mut log,
                    )
                    .reply
                    .unwrap();
                assert_eq!(archive["reply"], "archived", "{archive}");
                assert_eq!(task_delivery(&db), "suppressed");
                assert!(returns(&mut svc, &mut log).is_empty());
            }
        } else {
            assert_eq!(task_delivery(&db), "manual");
        }
        assert_eq!(saved_returns(&db), 0);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_disabled_parent_keeps_the_return_without_busy_waiting() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    let mut instance = svc
        .handle_request(1, true, false, &json!({"op":"instances"}), &mut log)
        .reply
        .unwrap()["instances"][0]
        .clone();
    assert_eq!(instance["id"], "fake");
    for enabled in [false, true] {
        instance["enabled"] = json!(enabled);
        let reply = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"update-instance","instance":instance}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "instance", "{reply}");
        let messages = returns(&mut svc, &mut log);
        if enabled {
            assert_eq!(messages.len(), 1);
            assert_eq!(task_delivery(&db), "delivered");
        } else {
            assert!(messages.is_empty());
            assert_eq!(task_delivery(&db), "ready");
            assert_ne!(svc.poll_timeout_ms(), 0);
        }
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_failed_parent_stop_blocks_a_ready_result_until_it_can_be_suppressed() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    db.execute_batch("CREATE TRIGGER deny_suppression BEFORE UPDATE OF delivery ON task_groups WHEN NEW.delivery='suppressed' BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
    let reply = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"stop","thread":"parent","turn":1}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(reply["code"], "storage-error", "{reply}");
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_delivery(&db), "ready");
    assert!((1..=1000).contains(&svc.poll_timeout_ms()));
    db.execute_batch("DROP TRIGGER deny_suppression;").unwrap();
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_delivery(&db), "suppressed");
    assert_eq!(saved_returns(&db), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_new_delegate_cannot_keep_a_wait_from_getting_its_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    let (auth, session) = mcp_credentials(&handle, "parent");
    let reply = svc
        .handle_request(
            2,
            false,
            true,
            &json!({
                "op":"mcp-call", "auth":auth, "session":session, "tool":"set_wait",
                "arguments":{"on":"notification_arrived","repeat":true}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    db.execute_batch(
        "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at,delivery,folder_id)
                      SELECT 'next','parent',2,'key','other',4,'collecting',folder_id FROM task_groups WHERE id='group'",
    )
    .unwrap();
    let other = second_assignment(&mut svc, &handle, &mut log, &db, "next", 0);
    finish_turn(&mut svc, &handle, &mut log, &other, 1);
    notify(&mut svc, &mut log, "Editor");
    assert!(returns(&mut svc, &mut log).is_empty());
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    for (turn, origin) in [(3, "task-result"), (4, "wait"), (5, "task-result")] {
        let starts: Vec<_> = svc
            .on_wake(&mut log)
            .broadcasts
            .into_iter()
            .filter(|b| b.message["event"] == "message")
            .collect();
        assert_eq!(starts.len(), 1);
        let event = &starts[0].message;
        assert_eq!(event["turn"], turn);
        assert_eq!(event["origin"], origin);
        if turn == 4 {
            notify(&mut svc, &mut log, "Viewer");
        } else {
            drive_report(&mut svc, &handle, &mut log, turn);
        }
        finish_turn(&mut svc, &handle, &mut log, "parent", turn);
    }
    assert_eq!(saved_returns(&db), 2);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn stopping_the_current_turn_withdraws_an_earlier_assignment_still_checking_its_folder() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let first = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"First","cwd":dir.0}),
            &mut log,
        )
        .reply
        .unwrap();
    let parent = first["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, parent, "main", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, parent, 1);
    let second = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":parent,"text":"Keep going"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(second["turn"], 2, "{second}");
    let group = json!({"op":"delegate","thread":parent,"turn":1,"key":"early","assignments":[
        {"instance":"fake","model":"example","effort":"high","brief":"Check this."}]});
    let pending = svc.handle_request(2, true, false, &group, &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    let stop = svc
        .handle_request(1, true, false, &json!({"op":"stop","thread":parent,"turn":2}), &mut log)
        .reply
        .unwrap();
    assert_eq!(stop["reply"], "ok", "{stop}");
    let replies = svc.take_peer_replies();
    let reply = &replies
        .iter()
        .find(|r| r.peer_id == 2)
        .expect("withdraw the pending assignment")
        .message;
    assert_eq!(reply["code"], "refused", "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("stopped"), "{reply}");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_result_waits_behind_a_turn_the_person_may_retry_and_after_every_queued_message() {
    use crowbar_lever::harness::Failure;
    use crowbar_protocol::lever::FailureCause;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Queued {
        Never,
        BeforeTheFailure,
        AfterTheFailure,
        TakenBack,
    }
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Goes {
        ByRetry,
        ByAnotherMessage,
    }
    let ends = |svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, turn, cause| {
        handle.push_event(HarnessEvent::PromptFinished {
            thread_id: "parent".into(),
            turn,
            outcome: TurnOutcome::Failed(Failure::new("ECONNREFUSED", Some(cause))),
        });
        svc.on_harness_readable(log);
    };
    let parent = |svc: &mut Service, log: &mut Log| {
        svc.handle_request(1, true, false, &json!({"op":"resume","thread":"parent"}), log)
            .reply
            .unwrap()
    };
    for queued in [
        Queued::Never,
        Queued::BeforeTheFailure,
        Queued::AfterTheFailure,
        Queued::TakenBack,
    ] {
        for goes in [Goes::ByRetry, Goes::ByAnotherMessage] {
            let case = format!("{queued:?} {goes:?}");
            let dir = TempDir::new();
            let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::Acp, true);
            working_parent(&mut svc, &handle, &mut log);
            let ask =
                |svc: &mut Service, log: &mut Log, request| svc.handle_request(1, true, false, &request, log).reply;
            let then = json!({"op":"send","thread":"parent","text":"Then this"});
            if queued != Queued::Never {
                handle.set_decline_steer(queued != Queued::AfterTheFailure);
                ask(&mut svc, &mut log, then);
                svc.on_harness_readable(&mut log);
            }
            ends(&mut svc, &handle, &mut log, 2, FailureCause::Unreachable);
            finish_turn(&mut svc, &handle, &mut log, &child, 1);
            if queued == Queued::AfterTheFailure {
                let steer = handle.calls().iter().find_map(|call| match call {
                    RecordedCall::Steer { steer, .. } => Some(*steer),
                    _ => None,
                });
                handle.push_event(HarnessEvent::SteerAnswered {
                    steer: steer.unwrap(),
                    taken: Err("The turn is over.".into()),
                });
                svc.on_harness_readable(&mut log);
            }
            let held = |svc: &mut Service, log: &mut Log| {
                for _ in 0..3 {
                    assert!(returns(svc, log).is_empty(), "{case}");
                }
                assert_eq!(task_delivery(&db), "ready", "{case}");
                assert_ne!(svc.poll_timeout_ms(), 0, "{case}");
                let record = parent(svc, log);
                assert_eq!(record["turns"].as_array().unwrap().len(), 2, "{case}");
                assert_eq!(record["turns"][0]["tasks"][0]["return_pending"], true, "{case}");
                record["turns"][1].clone()
            };
            let failed = held(&mut svc, &mut log);
            assert_eq!(failed["retry"], json!({}), "{case}");
            if queued == Queued::TakenBack {
                let id = &failed["queued"][0]["queued"];
                let back = ask(
                    &mut svc,
                    &mut log,
                    json!({"op":"unqueue","thread":"parent","queued":id}),
                );
                assert_eq!(back.unwrap()["reply"], "ok");
                held(&mut svc, &mut log);
            }
            let next = match goes {
                Goes::ByRetry => json!({"op":"send","thread":"parent","text":"","retry":{"turn":2}}),
                Goes::ByAnotherMessage => json!({"op":"send","thread":"parent","text":"Another"}),
            };
            ask(&mut svc, &mut log, next);
            let waited = matches!(queued, Queued::BeforeTheFailure | Queued::AfterTheFailure);
            for turn in 3..=(3 + u64::from(waited)) {
                assert_eq!(saved_returns(&db), 0, "{case}");
                finish_turn(&mut svc, &handle, &mut log, "parent", turn);
                svc.on_wake(&mut log);
            }
            let record = parent(&mut svc, &mut log);
            let said: Vec<_> = record["turns"].as_array().unwrap()[2..]
                .iter()
                .map(|turn| match turn["origin"].as_str() {
                    Some(origin) => origin,
                    None => turn["message"].as_str().unwrap(),
                })
                .collect();
            let wanted: &[&str] = match (goes, waited) {
                (Goes::ByRetry, true) => &["My next question", "Then this", "task-result"],
                (Goes::ByRetry, false) => &["My next question", "task-result"],
                (Goes::ByAnotherMessage, true) => &["Then this", "Another", "task-result"],
                (Goes::ByAnotherMessage, false) => &["Another", "task-result"],
            };
            assert_eq!(said, wanted, "{case}");
            svc.shutdown(&mut log).unwrap();
        }
    }

    let dir = TempDir::new();
    let (mut svc, handle, mut log, _db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    ends(&mut svc, &handle, &mut log, 2, FailureCause::ModelUnavailable);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert_eq!(returns(&mut svc, &mut log).len(), 1, "no other failure holds a result");
    svc.shutdown(&mut log).unwrap();
}

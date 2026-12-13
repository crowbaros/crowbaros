use super::*;

fn collecting(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, rusqlite::Connection, String) {
    let setup = assigned_turn(dir);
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

fn returns(svc: &mut Service, log: &mut Log) -> Vec<serde_json::Value> {
    svc.on_wake(log)
        .broadcasts
        .into_iter()
        .filter(|b| b.thread_id == "parent" && b.message["event"] == "message" && b.message["origin"] == "task-result")
        .map(|b| b.message)
        .collect()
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

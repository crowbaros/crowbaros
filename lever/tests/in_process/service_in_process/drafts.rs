use super::*;
use serde_json::Value;

const KEY: &str = "0123456789abcdef0123456789abcdef";

fn resolve(svc: &mut Service, log: &mut Log) -> Value {
    let check = json!({"op":"resolve-draft", "key": KEY});
    let outcome = svc.handle_request(7, false, false, &check, log);
    assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
    let answer = outcome.reply.unwrap();
    assert_eq!(answer["reply"], "draft-resolved", "{answer}");
    assert_eq!(answer["key"], KEY);
    answer["thread"].clone()
}

fn in_project(dir: &TempDir, svc: &mut Service, log: &mut Log) -> Value {
    let folder = dir.0.join("Books");
    std::fs::create_dir(&folder).unwrap();
    let open = json!({"op":"open-project", "path":folder});
    assert!(svc.handle_request(1, false, false, &open, log).reply.is_none());
    let project = project_reply(svc, log, 1)["project"].clone();
    assert!(project.is_string());
    json!({"op":"send", "draft_key":KEY, "text":"read", "cwd":folder, "project":project})
}

#[test]
fn resolution_before_the_first_turn_commit_closes_the_attempt_even_if_the_old_peer_is_still_live() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let start = in_project(&dir, &mut svc, &mut log);
    assert!(svc.handle_request(2, false, false, &start, &mut log).reply.is_none());
    assert!(resolve(&mut svc, &mut log).is_null());
    let refused = project_reply(&mut svc, &mut log, 2);
    assert_eq!(refused["reply"], "error");
    assert_eq!(refused["request"], KEY);
    assert!(resolve(&mut svc, &mut log).is_null());
    assert_eq!(handle.spawns(), 0);
    let mut retry = start;
    retry["draft_key"] = json!("a".repeat(32));
    assert!(svc.handle_request(3, false, false, &retry, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 3)["reply"], "sent");
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn stopping_a_first_send_during_its_folder_check_names_the_draft() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let start = in_project(&dir, &mut svc, &mut log);
    assert!(svc.handle_request(2, false, false, &start, &mut log).reply.is_none());
    let stop = json!({"op":"stop-all"});
    assert_eq!(
        svc.handle_request(5, true, false, &stop, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let refused = project_reply(&mut svc, &mut log, 2);
    assert_eq!(refused["code"], "refused", "{refused}");
    assert_eq!(refused["request"], KEY);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_lost_reply_resolves_to_the_saved_first_turn_after_restart_and_never_launches_again() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db) = build_service(&dir, full_capabilities(), None);
    let start = in_project(&dir, &mut svc, &mut log);
    assert!(svc.handle_request(2, false, false, &start, &mut log).reply.is_none());
    let sent = project_reply(&mut svc, &mut log, 2);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    svc.on_peer_gone(2);
    assert_eq!(resolve(&mut svc, &mut log), thread);
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "s-1", "ask-first");
    wait_for_project_prompt(&mut svc, &handle, &mut log, thread, 1);
    assert_eq!(
        handle
            .take_calls()
            .iter()
            .filter(|call| matches!(
                call, RecordedCall::SendPrompt { thread_id, turn:1, text, .. } if thread_id == thread && text == "read"
            ))
            .count(),
        1
    );
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    for _ in 0..2 {
        assert_eq!(resolve(&mut svc, &mut log), thread);
        let duplicate = svc
            .handle_request(4, false, false, &start, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 4));
        assert_eq!(duplicate["reply"], "error");
    }
    assert_eq!(handle.spawns(), 0);
    let db = rusqlite::Connection::open(db).unwrap();
    let saved: (i64, String, String, String, String) = db
        .query_row(
            "SELECT COUNT(*),project_id,cwd,message,state FROM threads JOIN turns ON threads.id=turns.thread_id",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(saved.0, 1);
    assert_eq!(saved.1, start["project"]);
    assert_eq!(saved.2, start["cwd"]);
    assert_eq!(saved.3, "read");
    assert_eq!(saved.4, "interrupted");
}

#[test]
fn a_draft_receipt_and_its_turn_commit_together_or_neither_can_start_work() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db) = build_service(&dir, full_capabilities(), None);
    let db = rusqlite::Connection::open(db).unwrap();
    db.execute_batch("CREATE TRIGGER full BEFORE INSERT ON draft_sends BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .unwrap();
    let start = json!({"op":"send", "draft_key":KEY, "text":"not sent"});
    let answer = svc.handle_request(2, false, false, &start, &mut log).reply.unwrap();
    assert_eq!(answer["code"], "storage-error");
    assert_eq!(answer["request"], KEY);
    let answer = svc
        .handle_request(3, false, false, &json!({"op":"resolve-draft", "key":KEY}), &mut log)
        .reply
        .unwrap();
    assert_eq!(answer["code"], "storage-error");
    assert_eq!(answer["request"], KEY);
    db.execute_batch("DROP TRIGGER full").unwrap();
    assert!(resolve(&mut svc, &mut log).is_null());
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM threads", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn draft_receipts_belong_to_the_drawer_and_only_to_first_sends() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    for bad in [json!(""), json!("a".repeat(33)), json!("?"), json!(42)] {
        for op in [
            json!({"op":"send", "text":"no", "draft_key":bad}),
            json!({"op":"resolve-draft", "key":bad}),
        ] {
            let answer = svc.handle_request(1, false, false, &op, &mut log).reply.unwrap();
            assert_eq!(answer["code"], "invalid-request", "{answer}");
        }
    }
    let start = json!({"op":"send", "text":"no", "draft_key":KEY});
    let answer = svc.handle_request(2, true, false, &start, &mut log).reply.unwrap();
    assert_eq!(answer["code"], "unauthorized");
    let check = json!({"op":"resolve-draft", "key":KEY});
    assert_eq!(
        svc.handle_request(2, true, false, &check, &mut log).reply.unwrap()["code"],
        "unsupported"
    );
    for request in [&start, &check] {
        for outcome in [
            svc.handle_thread_request(4, false, "t-book", request, &mut log),
            svc.handle_request_from(5, false, false, None, request, &mut log),
        ] {
            assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
            assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
        }
    }
    let followup = json!({"op":"send", "thread":"t-1", "text":"no", "draft_key":KEY});
    assert_eq!(
        svc.handle_request(3, false, false, &followup, &mut log).reply.unwrap()["code"],
        "invalid-request"
    );
    assert_eq!(handle.spawns(), 0);
    let sent = svc.handle_request(1, false, false, &start, &mut log).reply.unwrap();
    assert_eq!(sent["reply"], "sent");
    let refused = svc
        .handle_thread_request(4, false, "t-book", &check, &mut log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "unauthorized");
    assert!(refused.get("thread").is_none());
    assert_eq!(resolve(&mut svc, &mut log), sent["thread"]);
}

#[test]
fn removed_projects_leave_the_catalog_and_reopen_with_the_same_identity() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let start = in_project(&dir, &mut svc, &mut log);
    let id = &start["project"];
    let remove = json!({"op":"remove-project","project":id});
    let outcome = svc.handle_request(1, false, false, &remove, &mut log);
    assert_eq!(outcome.reply.unwrap()["reply"], "ok");
    assert_eq!(outcome.broadcasts[0].message["projects"], json!([]));
    svc.shutdown(&mut log).unwrap();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let request = json!({"op":"projects"});
    assert_eq!(
        svc.handle_request(1, false, false, &request, &mut log).reply.unwrap()["projects"],
        json!([])
    );
    let open = json!({"op":"open-project","path":start["cwd"]});
    assert!(svc.handle_request(1, false, false, &open, &mut log).reply.is_none());
    assert_eq!(&project_reply(&mut svc, &mut log, 1)["project"], id);
}

#[test]
fn a_missing_folder_is_only_offered_for_recovery_and_returns_when_restored() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let start = in_project(&dir, &mut svc, &mut log);
    let watch = json!({"op":"projects","watch":true});
    let outcome = svc.handle_request(2, true, false, &watch, &mut log);
    assert_eq!(outcome.subscribe.as_deref(), Some("@projects"));
    let book = dir.0.join("Books");
    let away = dir.0.join("Away");
    for (from, to, visible, absent) in [
        (&book, &away, "missing", "projects"),
        (&away, &book, "projects", "missing"),
    ] {
        std::fs::rename(from, to).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let events = svc.on_wake(&mut log);
            if let Some(event) = events.broadcasts.iter().find(|e| e.message["event"] == "projects") {
                assert_eq!(event.message[visible][0]["id"], start["project"]);
                assert!(event.message[absent].as_array().is_none_or(Vec::is_empty));
                assert!(!from.exists());
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    svc.on_peer_gone(2);
    assert_eq!(svc.poll_timeout_ms(), -1);
}

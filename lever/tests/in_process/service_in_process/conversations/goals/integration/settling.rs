use super::*;

fn observe(work: &mut Selection, peer: u64, point: &Value, action: &str) -> (Value, Vec<Value>) {
    let request = work.request(&Value::Null, json!({"type":action,"point":point}));
    let book = &mut work.book;
    assert!(book.ask(peer, &request).is_none());
    let deadline = Instant::now() + LIMIT;
    let mut notices = Vec::new();
    loop {
        let effects = book.svc.on_wake(&mut book.log);
        notices.extend(
            effects
                .broadcasts
                .into_iter()
                .filter(|event| {
                    event.thread_id == "@projects"
                        && (event.message["event"] == "files-edited" || event.message["event"] == "goals-changed")
                })
                .map(|event| event.message),
        );
        if let Some(reply) = effects.replies.into_iter().find(|reply| reply.peer_id == peer) {
            assert_eq!(reply.message["receipt"]["point"], *point, "{}", reply.message);
            return (reply.message, notices);
        }
        assert!(Instant::now() < deadline, "No reply to {request}");
        std::thread::yield_now();
    }
}

fn after_restart(mut work: Selection, state: &str, written: Value) {
    drop(work.book.svc);
    let (svc, harness, log, _) = build_service(&work.book.state, full_capabilities(), None);
    work.book.svc = svc;
    work.book.harness = harness;
    work.book.log = log;
    let page = work.page();
    let point = &page["status"][work.first["goal"].as_str().unwrap()]["integration"]["point"];
    assert!(point.is_string(), "{page}");
    let (before, notices) = observe(&mut work, DRAWER, point, "inspect");
    assert_eq!(before["receipt"]["state"], "interrupted", "{before}");
    assert_eq!(before["receipt"]["written"], written, "{before}");
    assert!(notices.is_empty(), "Inspection changed the goal: {notices:?}");
    let (review, notices) = observe(&mut work, TERMINAL, point, "review");
    assert_eq!(review["receipt"]["state"], state, "{review}");
    assert_eq!(review["receipt"]["written"], written, "{review}");
    if state == "applied" {
        assert!(review["recovery"]["digest"].is_string(), "{review}");
        assert_eq!(review["current"], true, "{review}");
    } else {
        assert!(review["recovery"]["digest"].is_null(), "{review}");
    }
    if state == "recovered" {
        assert_eq!(review["receipt"]["restored"], written, "{review}");
    }
    let (after, updates) = observe(&mut work, DRAWER, point, "inspect");
    assert_eq!(after["receipt"]["state"], state, "{after}");
    assert!(updates.is_empty(), "{updates:?}");
    let (again, updates) = observe(&mut work, TERMINAL, point, "review");
    assert_eq!(again["receipt"], review["receipt"], "{again}");
    assert!(
        updates.is_empty(),
        "A settled review triggered another refresh: {updates:?}"
    );
    let expected = if state == "applied" { "South" } else { "North" };
    assert_eq!(
        fs::read_to_string(work.book.folder.join("map")).unwrap(),
        format!("{expected}\nMiddle\nWest\n")
    );
    assert!(
        notices.iter().all(|event| event["event"] != "files-edited"),
        "{notices:?}"
    );
    assert!(
        notices.iter().any(|event| event["event"] == "goals-changed"
            && event["thread"] == work.thread
            && event["project"] == work.book.project),
        "The terminal settled the interrupted point as {state} without refreshing the drawer: {notices:?}"
    );
}

#[test]
fn goal_integration_review_notifies_the_drawer_after_an_interruption_before_the_first_write() {
    let mut work = Selection::new();
    let request = work.apply_request(&work.first.clone());
    let journal = rusqlite::Connection::open(work.book.state.0.join("recovery.db")).unwrap();
    journal
        .execute_batch(
            "CREATE TRIGGER refuse_write BEFORE INSERT ON points WHEN NEW.id LIKE 'apply-%'
             BEGIN SELECT RAISE(ABORT,'full'); END;
         CREATE TRIGGER refuse_resolution BEFORE UPDATE OF receipt ON integrations
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let failed = work.book.call_as(TERMINAL, &request);
    assert_eq!(failed["reply"], "error", "{failed}");
    journal
        .execute_batch("DROP TRIGGER refuse_write; DROP TRIGGER refuse_resolution;")
        .unwrap();
    drop(journal);
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"North\nMiddle\nWest\n"
    );
    after_restart(work, "unchanged", json!([]));
}

#[test]
fn goal_integration_review_notifies_the_drawer_when_a_completed_recovery_was_not_recorded() {
    let mut work = Selection::new();
    let point = work.apply(&work.first.clone());
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"South\nMiddle\nWest\n"
    );
    let review = work.review(&point);
    let request = work.request(
        &Value::Null,
        json!({"type":"recover","point":point,
        "preview":review["recovery"]["digest"]}),
    );
    let journal = rusqlite::Connection::open(work.book.state.0.join("recovery.db")).unwrap();
    journal
        .execute_batch(
            "CREATE TRIGGER refuse_resolution BEFORE UPDATE OF receipt ON integrations
             WHEN NEW.receipt->>'$.state'='recovered' BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let failed = work.book.call_as(TERMINAL, &request);
    assert_eq!(failed["reply"], "error", "{failed}");
    journal.execute_batch("DROP TRIGGER refuse_resolution;").unwrap();
    drop(journal);
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"North\nMiddle\nWest\n"
    );
    after_restart(work, "recovered", json!(["map"]));
}

#[test]
fn goal_integration_review_clears_a_recovery_that_stopped_before_its_first_swap() {
    let mut work = Selection::new();
    let point = work.apply(&work.first.clone());
    let review = work.review(&point);
    let request = work.request(
        &Value::Null,
        json!({"type":"recover","point":point,"preview":review["recovery"]["digest"]}),
    );
    let journal = rusqlite::Connection::open(work.book.state.0.join("recovery.db")).unwrap();
    journal
        .execute_batch(
            "CREATE TRIGGER refuse_stage BEFORE UPDATE OF staged ON points WHEN NEW.parent IS NOT NULL
             BEGIN SELECT RAISE(ABORT,'full'); END;
         CREATE TRIGGER refuse_drop BEFORE DELETE ON points WHEN OLD.parent IS NOT NULL
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let failed = work.book.call_as(TERMINAL, &request);
    assert_eq!(failed["reply"], "error", "{failed}");
    journal
        .execute_batch("DROP TRIGGER refuse_stage; DROP TRIGGER refuse_drop;")
        .unwrap();
    drop(journal);
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"South\nMiddle\nWest\n"
    );
    after_restart(work, "applied", json!(["map"]));
}

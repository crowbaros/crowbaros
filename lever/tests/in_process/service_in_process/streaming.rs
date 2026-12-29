use super::*;

#[test]
fn pieces_reach_the_drawer_and_resume_before_the_timer_and_stop_saves_before_the_harness_answers() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    let db = rusqlite::Connection::open(path).unwrap();
    let saved = || {
        db.query_row(
            "SELECT t.answer||ifnull(s.body,'') FROM turns t LEFT JOIN saved_text s
             ON t.id=s.turn_id AND s.thought='' WHERE t.thread_id=?1 AND t.state='working'",
            [&thread],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    let say = |svc: &mut Service, log: &mut Log, piece: &str| {
        handle.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: piece.into(),
        });
        let events = svc.on_harness_readable(log).broadcasts;
        let words: Vec<_> = events
            .iter()
            .filter(|b| b.message["event"] == "text")
            .map(|b| b.message["text"].as_str().unwrap())
            .collect();
        assert_eq!(words, [piece]);
    };
    say(&mut svc, &mut log, "One");
    say(&mut svc, &mut log, " two");
    assert_eq!(saved(), "One");
    assert!((0..=50).contains(&svc.poll_timeout_ms()));
    let resume = svc.handle_request(2, true, false, &json!({"op":"resume","thread":thread}), &mut log);
    assert_eq!(resume.reply.unwrap()["turns"][0]["answer"], "One two");
    std::thread::sleep(Duration::from_millis(51));
    assert_eq!(svc.poll_timeout_ms(), 0);
    let events = svc.on_wake(&mut log).broadcasts;
    assert!(!events.iter().any(|b| b.message["event"] == "text"));
    assert_eq!(saved(), "One two");
    say(&mut svc, &mut log, " three");
    assert_eq!(saved(), "One two");
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":thread,"turn":1}), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    assert_eq!(saved(), "One two three");
}

#[test]
fn a_retryable_batch_write_at_turn_end_keeps_the_complete_successful_answer() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON text_parts BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "One".into(),
        },
        HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: " two".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    let updates = svc.on_harness_readable(&mut log).broadcasts;
    db.execute_batch("DROP TRIGGER refuse").unwrap();
    svc.on_wake(&mut log);
    let (answer, state, incomplete): (String, String, bool) = db
        .query_row(
            "SELECT answer,state,incomplete FROM turns WHERE thread_id=?1 AND turn_number=1",
            [&thread],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(answer, "One two");
    assert_eq!(state, "done");
    assert!(!incomplete);
    assert!(updates.iter().any(|event| event.message["event"] == "done"));
    assert!(!updates.iter().any(|event| event.message["event"] == "failed"));
}

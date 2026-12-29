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

#[test]
fn an_inline_share_saves_the_words_before_it_even_if_another_waiting_thread_cannot_save() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.state.lock().unwrap().snapshot = foot_multi_window_snapshot();
    let (mut svc, handle, mut log, path) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse BEFORE INSERT ON text_parts WHEN NEW.text=' later'
         BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    for (peer, suffix, expected) in [(81, " later", "Read"), (82, " it.", "Read it.")] {
        let sent = svc.handle_request(1, false, false, &json!({"op":"send","text":"Look"}), &mut log);
        let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(
            &mut svc,
            &handle,
            &mut log,
            &thread,
            &format!("session-{peer}"),
            "ask-first",
        );
        let (auth, session) = mcp_credentials(&handle, &thread);
        handle.push_events(["Read", suffix].map(|text| HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: text.into(),
        }));
        svc.on_harness_readable(&mut log);
        let ask = svc.handle_request(
            peer,
            false,
            true,
            &json!({"op":"mcp-call","auth":auth,"session":session,"tool":"read_terminal","arguments":{"id":"0x1"}}),
            &mut log,
        );
        assert!(ask.reply.is_none());
        assert!(
            ask.broadcasts
                .iter()
                .any(|event| event.message["event"] == "share-request" && event.message["state"] == "waiting")
        );
        let stored: String = db
            .query_row(
                "SELECT t.answer||ifnull(s.body,'') FROM turns t LEFT JOIN saved_text s
             ON t.id=s.turn_id AND s.thought='' WHERE t.thread_id=?1",
                [&thread],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, expected);
    }
}

#[test]
fn a_blocked_stream_logs_once_until_it_recovers_and_can_report_a_new_failure() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    let db = rusqlite::Connection::open(path).unwrap();
    let failures = || {
        std::fs::read_to_string(dir.0.join("lever.log"))
            .unwrap()
            .matches("could not save streamed text")
            .count()
    };
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Here".into(),
    });
    svc.on_harness_readable(&mut log);
    for (piece, count) in [(" we", 1), (" go", 2)] {
        db.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON text_parts BEGIN SELECT RAISE(ABORT,'full'); END;")
            .unwrap();
        handle.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: piece.into(),
        });
        svc.on_harness_readable(&mut log);
        for pause in [51, 251] {
            std::thread::sleep(Duration::from_millis(pause));
            svc.on_wake(&mut log);
            assert_eq!(failures(), count);
        }
        db.execute_batch("DROP TRIGGER refuse").unwrap();
        std::thread::sleep(Duration::from_millis(251));
        svc.on_wake(&mut log);
    }
    let saved: String = db
        .query_row(
            "SELECT t.answer||s.body FROM turns t JOIN saved_text s ON t.id=s.turn_id",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, "Here we go");
}

#[test]
fn a_refused_full_batch_still_reaches_the_drawer_and_can_finish_complete() {
    let full = "é".repeat(4096);
    for thought in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
        let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON text_parts BEGIN SELECT RAISE(ABORT,'full'); END;")
            .unwrap();
        handle.push_events(["Start", &full].map(|text| {
            if thought {
                HarnessEvent::ThoughtChunk {
                    thread_id: thread.clone(),
                    harness_thought_id: Some("idea".into()),
                    text: text.into(),
                }
            } else {
                HarnessEvent::TextChunk {
                    thread_id: thread.clone(),
                    text: text.into(),
                }
            }
        }));
        let shown = svc.on_harness_readable(&mut log).broadcasts;
        let event = if thought { "thought" } else { "text" };
        assert!(
            shown
                .iter()
                .any(|b| b.message["event"] == event && b.message["text"] == full)
        );
        db.execute_batch("DROP TRIGGER refuse").unwrap();
        handle.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        let end = svc.on_harness_readable(&mut log).broadcasts;
        assert!(end.iter().any(|b| b.message["event"] == "done"));
        let (state, incomplete, text): (String, bool, String) = db.query_row(
            "SELECT t.state,t.incomplete,coalesce(h.text,t.answer) FROM turns t LEFT JOIN thoughts h USING(thread_id,turn_number)",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        ).unwrap();
        assert_eq!(state, "done");
        assert!(!incomplete);
        assert_eq!(text, format!("Start{full}"));
    }
}

#[test]
fn an_unshared_capture_saves_words_that_arrived_while_the_worker_was_busy() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture("0x1", json!({"title":"notes.md","width":1280,"height":800}));
    let (mut svc, handle, mut log, path) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let db = rusqlite::Connection::open(path).unwrap();
    let sent = svc.handle_request(1, false, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    let (auth, session) = mcp_credentials(&handle, &thread);
    let capture = svc.handle_request(
        81,
        false,
        true,
        &json!({"op":"mcp-call","auth":auth,"session":session,"tool":"capture_window","arguments":{"id":"0x1"}}),
        &mut log,
    );
    assert!(capture.reply.is_none());
    assert!(
        !capture
            .broadcasts
            .iter()
            .any(|item| item.message["event"] == "share-request")
    );
    handle.push_events(["Read", " the notes."].map(|text| HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: text.into(),
    }));
    svc.on_harness_readable(&mut log);
    let captured = wait_capture(&mut svc, &mut log);
    assert!(
        captured
            .broadcasts
            .iter()
            .any(|item| item.message["event"] == "share-request" && item.message["state"] == "waiting")
    );
    let saved: String = db
        .query_row(
            "SELECT t.answer||ifnull(s.body,'') FROM turns t LEFT JOIN saved_text s
         ON t.id=s.turn_id AND s.thought='' WHERE t.thread_id=?1",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, "Read the notes.");
}

fn words_and_ends(events: &[crowbar_lever::service::Broadcast]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|b| match b.message["event"].as_str()? {
            "text" => b.message["text"].as_str(),
            "interrupted" => Some("interrupted"),
            _ => None,
        })
        .collect()
}

#[test]
fn words_written_between_the_last_read_and_the_exit_reach_the_drawer_before_the_turn_ends() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    handle.buffer_events(
        &thread,
        ["Found ", "it."].map(|text| HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: text.into(),
        }),
    );
    handle.mark_exited(&thread);
    let events = svc
        .on_harness_readable_for(&crowbar_lever::service::HarnessKey::Thread(thread.clone()), &mut log)
        .broadcasts;
    assert_eq!(words_and_ends(&events), ["Found ", "it.", "interrupted"]);
    let saved = svc.handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log);
    let turn = &saved.reply.unwrap()["turns"][0];
    assert_eq!(turn["answer"], "Found it.");
    assert_eq!(turn["state"], "interrupted");
}

#[test]
fn words_a_harness_wrote_before_it_closed_its_input_reach_the_drawer_before_the_turn_ends() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Found it.".into(),
    });
    handle.close_input(&thread);
    let events = svc
        .on_harness_writable_for(&crowbar_lever::service::HarnessKey::Thread(thread.clone()), &mut log)
        .broadcasts;
    assert_eq!(words_and_ends(&events), ["Found it.", "interrupted"]);
}

#[test]
fn words_written_just_after_lever_finds_the_harness_running_are_read_before_it_is_torn_down() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    let say = |text: &str| HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: text.into(),
    };
    handle.push_event(say("Found "));
    handle.exit_after_next_look(&thread, say("it."));
    let key = crowbar_lever::service::HarnessKey::Thread(thread.clone());
    let mut events = svc.on_harness_readable_for(&key, &mut log).broadcasts;
    assert_eq!(words_and_ends(&events), ["Found "]);
    events.extend(svc.on_wake(&mut log).broadcasts);
    assert_eq!(words_and_ends(&events), ["Found ", "it.", "interrupted"]);
}

#[test]
fn a_harness_that_starts_anew_during_the_read_after_a_failed_write_goes_on_with_the_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"Look"}), &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "session", "ask-first");
    handle.take_calls();
    handle.close_input(&thread);
    handle.restart_on_next_read(&thread);
    let key = crowbar_lever::service::HarnessKey::Thread(thread.clone());
    let events = svc.on_harness_writable_for(&key, &mut log).broadcasts;
    assert_eq!(words_and_ends(&events), Vec::<&str>::new());
    assert!(!handle.take_calls().contains(&RecordedCall::KilledTree));
    let saved = svc.handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log);
    assert_eq!(saved.reply.unwrap()["turns"][0]["state"], "working");
}

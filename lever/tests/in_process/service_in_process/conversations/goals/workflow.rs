mod dependency;
mod requests;

use requests::{CORRECTION, Counts, ENDING_TEXT, Goals, NOTES_TEXT, Sent};

use super::*;

fn start_writer(book: &mut Book, thread: &str, session: &str, turn: u64) {
    book.harness.set_session_effort(
        session,
        EffortSelector {
            current: "high".into(),
            options: vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }],
        },
    );
    drive_harness_start(&mut book.svc, &mut book.log, thread);
    book.harness.set_session_mode(session, "ask-first");
    book.harness.buffer_events(thread, [HarnessEvent::Initialized]);
    book.svc.on_harness_readable(&mut book.log);
    book.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.into(),
        session_id: session.into(),
        afresh: false,
        catalog: Some(one_model_catalog("writer")),
        current_model: Some("writer".into()),
    });
    book.svc.on_harness_readable(&mut book.log);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, turn);
}

fn repeat_wait(book: &mut Book, thread: &str) -> Value {
    let (auth, session) = mcp_credentials(&book.harness, thread);
    let request = json!({
        "op":"mcp-call", "auth":auth, "session":session, "tool":"set_wait",
        "arguments":{"on":"notification_arrived","repeat":true}
    });
    book.svc
        .handle_request(5, false, true, &request, &mut book.log)
        .reply
        .unwrap()
}

fn send_prompts(book: &Book, thread: &str) -> Vec<(u64, String)> {
    book.harness
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id, turn, text, ..
            } if thread_id == thread => Some((turn, text)),
            _ => None,
        })
        .collect()
}

#[test]
fn g9_cross_client_project_workflow_keeps_requests_goals_and_receipts_distinct_through_restart() {
    let independent = run_seven(false);
    let conversation = run_seven(true);
    println!("Independent threads {independent:?}\nProject conversations {conversation:?}");
    assert_eq!(
        independent,
        Counts {
            manual_thread_switches: 4,
            target_changes: 4,
            interruptions: 2,
            misplaced: 0,
            unverified: 0
        }
    );
    assert_eq!(
        conversation,
        Counts {
            manual_thread_switches: 2,
            ..independent
        }
    );
}

fn run_seven(project: bool) -> Counts {
    let mut book = Book::open();
    git2::Repository::init(&book.folder).expect("initialize the disposable repository");
    let chapter = book.folder.join("chapter.md");
    std::fs::write(&chapter, "Page 17. The river crossing.\n").unwrap();
    std::fs::write(book.folder.join("notes.md"), NOTES_TEXT).unwrap();
    let manuscript = book.dir.0.join("Manuscript");
    let second_project = book.call(json!({"op":"open-project","path":manuscript,"create":true}))["project"].clone();
    std::fs::write(manuscript.join("draft.md"), "manuscript\n").unwrap();
    dependency::prepare(&mut book);
    let goals = project.then(|| Goals::open(&mut book));
    let sent = requests::send_seven(&mut book, goals.as_ref(), &second_project);
    let [notes, references, ending, overlap, citation, appendix, manuscript_send] = &sent;
    let (reference_turn, ending_turn, citation_turn, hold) =
        if project { (2, 3, 4, "goal") } else { (1, 1, 1, "stop") };
    let thread = citation.thread();
    let before_correction = book.harness.calls();
    let steering_attempts = before_correction
        .iter()
        .filter(|call| matches!(call, RecordedCall::Steer { .. }))
        .count();
    assert_eq!(steering_attempts, if project { 0 } else { 2 });
    let correction = if let Some(goals) = &goals {
        let correction = book.change(
            &goals.thread,
            7,
            json!({
                "kind":"correct","goal":goals.references["goal"],"expected_revision":1,"text":CORRECTION
            }),
        );
        let corrected = change_and_drop(&mut book, &correction, overlap);
        assert_eq!(corrected["revision"], 2);
        assert_eq!(corrected["routes"][0]["review"], true);
        assert_eq!(book.call_as(TERMINAL, &overlap.request)["reply"], "error");
        Some(correction)
    } else {
        correct_thread(&mut book, references.thread(), overlap);
        None
    };
    check_cancellation(&book, &before_correction, references.thread(), reference_turn);
    end_turn(
        &mut book,
        references.thread(),
        reference_turn,
        "Partial references",
        TurnOutcome::Stopped,
    );
    wait_for_project_prompt(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        ending.thread(),
        ending_turn,
    );
    assert_eq!(repeat_wait(&mut book, ending.thread())["ok"], true);
    if !project {
        take_back(&mut book, appendix);
    }
    std::fs::write(book.folder.join("ending.md"), ENDING_TEXT).unwrap();
    end_turn(&mut book, ending.thread(), ending_turn, ENDING_TEXT, TurnOutcome::Done);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, citation_turn);
    let calls_before_stop = book.harness.calls().len();
    let stop = if let Some(goals) = &goals {
        let stop = book.change(
            &goals.thread,
            8,
            json!({
                "kind":"stop","goal":goals.ending["goal"],"expected_revision":1
            }),
        );
        assert_eq!(change_and_drop(&mut book, &stop, appendix)["state"], "stopped");
        Some(stop)
    } else {
        assert_eq!(book.call(json!({"op":"stop","thread":ending.thread()}))["reply"], "ok");
        None
    };
    assert!(
        book.harness.calls()[calls_before_stop..]
            .iter()
            .all(|call| !matches!(call, RecordedCall::CancelSession { .. }))
    );
    check_held_wait(&mut book, ending.thread(), hold);
    let prompted = book
        .harness
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id, turn, text, ..
            } => Some((thread_id, turn, text)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let order = if project {
        [
            (notes, 1),
            (references, 2),
            (manuscript_send, 1),
            (ending, 3),
            (citation, 4),
        ]
    } else {
        [
            (notes, 1),
            (references, 1),
            (ending, 1),
            (citation, 1),
            (manuscript_send, 1),
        ]
    };
    assert_eq!(
        prompted,
        order.map(|(item, turn)| (
            item.thread().to_owned(),
            turn,
            item.request["text"].as_str().unwrap().to_owned()
        ))
    );
    let decision = answer_while_notes_progress(&mut book, thread, notes.thread());
    let group = dependency::complete(&mut book, thread, citation_turn);
    book.svc.on_peer_gone(DRAWER);
    book.svc.on_peer_gone(TERMINAL);
    drop(book.svc);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;

    let held = dependency::held(&mut book, thread, &group);
    check_held_wait(&mut book, ending.thread(), hold);
    book.assert_no_work();
    assert_eq!(book.harness.spawns(), 0);
    std::fs::write(&chapter, "after\n").unwrap();
    let calls_before_receipts = book.harness.calls();
    let spawns_before_receipts = book.harness.spawns();
    check_draft(&mut book, notes);
    if let (Some(correction), Some(stop)) = (&correction, &stop) {
        assert_eq!(book.call_as(TERMINAL, correction)["replayed"], true);
        assert_eq!(book.call_as(DRAWER, stop)["replayed"], true);
        references.replay(&mut book, TERMINAL);
        ending.replay(&mut book, DRAWER);
        citation.replay(&mut book, TERMINAL);
        manuscript_send.replay(&mut book, DRAWER);
        for (item, peer) in [(overlap, TERMINAL), (appendix, DRAWER)] {
            assert_eq!(book.call_as(peer, &item.request)["code"], "invalid-request");
            let withdrawn = book
                .db
                .query_row(
                    "SELECT withdrawn FROM draft_sends WHERE key=?1",
                    [item.request["draft_key"].as_str().unwrap()],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap();
            assert!(withdrawn, "{}", item.request["draft_key"]);
        }
    } else {
        check_draft(&mut book, ending);
        let saved = book.call(json!({"op":"resume","thread":references.thread()}));
        assert_eq!(saved["turns"][0]["steered"][0]["text"], CORRECTION, "{saved}");
    }
    let resumed = book.call_as(TERMINAL, &json!({"op":"resume","thread":thread}));
    assert_eq!(resumed["reply"], "resumed", "{resumed}");
    let turns = resumed["turns"].as_array().unwrap();
    assert_eq!(turns.len() as u64, citation_turn);
    let interrupted = turns.last().unwrap();
    assert_eq!(interrupted["state"], "interrupted");
    assert_eq!(interrupted["requests"][0]["request"], decision);
    assert_eq!(interrupted["requests"][0]["answer"], "once");
    let counts = requests::measure(&mut book, &sent, goals.as_ref(), &second_project);
    assert_eq!(book.harness.calls(), calls_before_receipts);
    assert_eq!(book.harness.spawns(), spawns_before_receipts);
    check_file_change(&mut book, thread, citation_turn + 1, project);
    if let Some(goals) = &goals {
        check_goals(&mut book, goals, &held);
    }
    counts
}

fn change_and_drop(book: &mut Book, change: &Value, item: &Sent) -> Value {
    let changed = book.svc.handle_request(DRAWER, false, false, change, &mut book.log);
    let receipt = changed.reply.unwrap();
    assert_eq!(receipt["reply"], "goal-changed", "{receipt}");
    let dropped: Vec<_> = changed
        .broadcasts
        .iter()
        .filter(|event| event.message["event"] == "queued" && event.message["state"] == "dropped")
        .map(|event| &event.message["queued"])
        .collect();
    assert_eq!(dropped, [&item.receipt["queued"]]);
    receipt["goal"].clone()
}

fn take_back(book: &mut Book, item: &Sent) {
    let withdrawal = json!({"op":"unqueue","thread":item.thread(),"queued":item.receipt["queued"]});
    assert_eq!(book.call(withdrawal)["reply"], "ok");
}

fn correct_thread(book: &mut Book, thread: &str, overlap: &Sent) {
    take_back(book, overlap);
    let sent = book.call(json!({"op":"send","thread":thread,"text":CORRECTION}));
    answer_steer(book, thread, CORRECTION, &sent, Ok(()));
    assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
}

fn check_cancellation(book: &Book, before: &[RecordedCall], thread: &str, turn: u64) {
    let session = before
        .iter()
        .find_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id,
                turn: sent,
                session_id,
                ..
            } if thread_id == thread && *sent == turn => Some(session_id.as_str()),
            _ => None,
        })
        .expect("the references turn reached its session");
    let cancelled = book
        .harness
        .calls()
        .into_iter()
        .skip(before.len())
        .filter_map(|call| match call {
            RecordedCall::CancelSession { session_id } => Some(session_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(cancelled, [session]);
}

fn answer_steer(book: &mut Book, thread: &str, message: &str, sent: &Value, taken: Result<(), String>) {
    assert_eq!(sent["state"], "steering", "{sent}");
    let steer = book
        .harness
        .calls()
        .into_iter()
        .find_map(|call| match call {
            RecordedCall::Steer {
                thread_id, steer, text, ..
            } if thread_id == thread && text == message => Some(steer),
            _ => None,
        })
        .unwrap();
    let accepted = taken.is_ok();
    book.harness.push_event(HarnessEvent::SteerAnswered { steer, taken });
    let effects = book.svc.on_harness_readable(&mut book.log);
    assert!(effects.broadcasts.iter().any(|event| {
        event.thread_id == thread
            && event.message["queued"] == sent["queued"]
            && if accepted {
                event.message["event"] == "steered"
            } else {
                event.message["state"] == "queued"
            }
    }));
}

fn end_turn(book: &mut Book, thread: &str, turn: u64, text: &str, outcome: TurnOutcome) {
    book.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: thread.into(),
            text: text.into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.into(),
            turn,
            outcome,
        },
    ]);
    book.svc.on_harness_readable(&mut book.log);
}

fn check_held_wait(book: &mut Book, thread: &str, held: &str) {
    let wait = book
        .db
        .query_row(
            "SELECT held,pending IS NULL FROM waits WHERE thread_id=?1",
            [thread],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .unwrap();
    assert_eq!(wait, (held.to_owned(), true));
    let before = book.harness.calls();
    let wake = book.svc.on_wake(&mut book.log);
    assert!(wake.broadcasts.iter().all(|event| event.message["origin"] != "wait"));
    notify(&mut book.svc, &mut book.log, "Editor");
    for _ in 0..3 {
        let wake = book.svc.on_wake(&mut book.log);
        assert!(wake.broadcasts.iter().all(|event| event.message["origin"] != "wait"));
    }
    assert_eq!(book.harness.calls(), before);
}

fn answer_while_notes_progress(book: &mut Book, thread: &str, notes: &str) -> String {
    book.harness.push_event(command_request(thread, 77));
    let effects = book.svc.on_harness_readable(&mut book.log);
    let request_id = effects
        .broadcasts
        .iter()
        .find(|event| event.thread_id == thread && event.message["event"] == "request")
        .and_then(|event| event.message["request"].as_str())
        .expect("the drawer receives the real decision")
        .to_owned();
    book.harness.push_event(HarnessEvent::TextChunk {
        thread_id: notes.into(),
        text: NOTES_TEXT.into(),
    });
    let progress = book.svc.on_harness_readable(&mut book.log);
    assert!(progress.broadcasts.iter().any(|event| {
        event.thread_id == notes && event.message["event"] == "text" && event.message["text"] == NOTES_TEXT
    }));
    let misplaced = book.call(json!({"op":"answer","thread":notes,"request":request_id,"answer":"once"}));
    assert_eq!(misplaced["reply"], "error", "{misplaced}");
    assert!(permission_answers(&book.harness).is_empty());
    let answered = book.call(json!({"op":"answer","thread":thread,"request":request_id,"answer":"once"}));
    assert_eq!(answered["reply"], "ok", "{answered}");
    assert_eq!(permission_answers(&book.harness), [(77, Some("once".into()))]);
    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: notes.into(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    book.svc.on_harness_readable(&mut book.log);
    request_id
}

fn check_draft(book: &mut Book, item: &Sent) {
    assert_eq!(book.call_as(DRAWER, &item.request)["code"], "refused");
    let resolved = book.call(json!({"op":"resolve-draft","key":item.request["draft_key"]}));
    assert_eq!(resolved["thread"], item.thread(), "{resolved}");
}

fn check_file_change(book: &mut Book, thread: &str, turn: u64, project: bool) {
    let post_restart = if project {
        json!({
            "op":"send", "project":book.project, "conversation":book.project, "cwd":book.folder,
            "draft_key":"g9-post-restart", "workspace":{"type":"root","folder":book.folder},
            "expected_mode":"ask-first", "text":"Confirm the changed chapter"
        })
    } else {
        json!({"op":"send","thread":thread,"text":"Confirm the changed chapter"})
    };
    let post_sent = book.call_as(TERMINAL, &post_restart);
    assert_eq!(post_sent["turn"], turn, "{post_sent}");
    start_writer(book, thread, "book-reconnect", turn);
    assert_eq!(
        send_prompts(book, thread),
        [(turn, "Confirm the changed chapter".into())]
    );
    std::fs::write(book.folder.join("chapter.md"), "final\n").unwrap();
    finish_turn(&mut book.svc, &book.harness, &mut book.log, thread, turn);
    let deadline = Instant::now() + LIMIT;
    loop {
        let effects = book.svc.on_wake(&mut book.log);
        assert!(effects.broadcasts.iter().all(|event| event.message["origin"] != "wait"));
        if effects.broadcasts.iter().any(|event| {
            event.thread_id == thread && event.message["event"] == "turn-changes" && event.message["turn"] == turn
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "missing changes for turn {turn}");
        std::thread::yield_now();
    }
    let before = book.harness.calls();
    let spawns = book.harness.spawns();
    notify(&mut book.svc, &mut book.log, "Editor");
    for _ in 0..3 {
        let wake = book.svc.on_wake(&mut book.log);
        assert!(wake.broadcasts.iter().all(|event| event.message["origin"] != "wait"));
    }
    if project {
        let post_receipt = book.call_as(TERMINAL, &post_restart);
        assert_eq!(
            post_receipt,
            json!({"reply":"draft-resolved","key":post_restart["draft_key"],"thread":thread})
        );
    }
    assert_eq!(book.harness.calls(), before);
    assert_eq!(book.harness.spawns(), spawns);
    let changes = book.call(json!({"op":"read-changes","thread":thread,"turn":turn}));
    assert_eq!(changes["files"][0]["path"], "chapter.md", "{changes}");
    assert_eq!(changes["files"][0]["kind"], "modified", "{changes}");
    let history = book.call_as(TERMINAL, &json!({"op":"resume","thread":thread}));
    let turns = history["turns"].as_array().unwrap();
    assert_eq!(turns.len() as u64, turn);
    assert_eq!(turns[turns.len() - 2]["state"], "interrupted");
    assert_eq!(turns.last().unwrap()["changes"]["files"], 1);
}

fn check_goals(book: &mut Book, expected: &Goals, held: &[Value]) {
    let thread = &expected.thread;
    let page = book.call(book.goals(thread));
    let [references, ending, citation] = page["goals"].as_array().unwrap().as_slice() else {
        panic!("{page}")
    };
    assert_eq!(references["goal"], expected.references["goal"]);
    assert_eq!(references["text"], CORRECTION);
    assert_eq!(references["revision"], 2);
    assert_eq!(references["state"], "open");
    assert_eq!(references["routes"][0]["review"], true);
    assert_eq!(ending["goal"], expected.ending["goal"]);
    assert_eq!(ending["state"], "stopped");
    assert_eq!(ending["revision"], 2);
    assert_eq!(citation["goal"], expected.citation["goal"]);
    assert_eq!(citation["revision"], 1);
    assert_eq!(citation["state"], "open");
    for (goal, turn, state, count) in [
        (references, 2, "stopped", 1),
        (ending, 3, "done", 1),
        (citation, 4, "interrupted", 3),
    ] {
        let routes = goal["routes"].as_array().unwrap();
        assert_eq!(routes.len(), count, "{goal}");
        let direct = routes.iter().find(|route| route.get("task").is_none()).unwrap();
        assert_eq!(direct["destination"], json!({"thread":thread,"turn":turn}));
        assert_eq!(direct["state"], state, "{goal}");
        for route in routes {
            assert_eq!(route["source_turn"], turn);
            assert_eq!(route["revision"], 1);
            assert_eq!(route["sent"], true, "{goal}");
        }
    }
    let routes = citation["routes"].as_array().unwrap();
    for task in held {
        let route = routes.iter().find(|route| route["task"] == task["id"]).unwrap();
        assert_eq!(route["destination"], task["child"]);
        assert_eq!(route["state"], "done");
    }
    assert_eq!(
        book.db
            .query_row("SELECT count(*) FROM goal_revisions", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        5
    );
}

#[test]
fn g9_restart_holds_an_assignment_result_until_the_parent_reconnects_and_recovers_it() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch(
        "UPDATE threads SET mode='full-access',harness_instance='fake',session_instance='fake'
         WHERE id='parent';
         UPDATE task_groups SET delivery='collecting';",
    )
    .unwrap();
    let parent_start = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":"parent","text":"Parent work"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(parent_start["turn"], 2, "{parent_start}");
    drive_init_and_session(&mut svc, &handle, &mut log, "parent", "parent", "full-access");
    wait_for_project_prompt(&mut svc, &handle, &mut log, "parent", 2);
    db.execute_batch(
        "CREATE TRIGGER deny_claim BEFORE UPDATE OF return_turn ON task_groups
         BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let before_restart = svc.on_wake(&mut log);
    assert!(
        !before_restart
            .broadcasts
            .iter()
            .any(|event| event.message["origin"] == "task-result")
    );
    assert_eq!(
        db.query_row("SELECT delivery FROM task_groups WHERE id='group'", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "ready"
    );
    drop(svc);
    db.execute_batch("DROP TRIGGER deny_claim").unwrap();

    let (mut restarted, parent_handle, mut parent_log, _) = build_service(&dir, full_capabilities(), None);
    let after_restart = restarted.on_wake(&mut parent_log);
    assert!(
        !after_restart
            .broadcasts
            .iter()
            .any(|event| event.message["origin"] == "task-result")
    );
    assert_eq!(
        db.query_row("SELECT delivery FROM task_groups WHERE id='group'", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "held"
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM turns WHERE thread_id='parent' AND origin='task-result'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );

    let held_tasks = restarted
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"tasks","thread":"parent"}),
            &mut parent_log,
        )
        .reply
        .unwrap();
    let held_task = &held_tasks["tasks"][0];
    assert_eq!(held_task["state"], "done", "{held_tasks}");
    assert_eq!(held_task["recovery"]["state"], "held", "{held_tasks}");

    let reconnect = restarted
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":"parent","text":"Reconnect"}),
            &mut parent_log,
        )
        .reply
        .unwrap();
    assert_eq!(reconnect["turn"], 3, "{reconnect}");
    drive_init_and_session(
        &mut restarted,
        &parent_handle,
        &mut parent_log,
        "parent",
        "parent-reconnect",
        "full-access",
    );
    wait_for_project_prompt(&mut restarted, &parent_handle, &mut parent_log, "parent", 3);
    parent_handle.push_events([
        HarnessEvent::TextChunk {
            thread_id: "parent".into(),
            text: "ok-3".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: "parent".into(),
            turn: 3,
            outcome: TurnOutcome::Done,
        },
    ]);
    let finished = restarted.on_harness_readable(&mut parent_log);
    assert!(
        finished
            .broadcasts
            .iter()
            .all(|event| event.message["origin"] != "task-result")
    );
    let reconnect_tasks = restarted
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"tasks","thread":"parent"}),
            &mut parent_log,
        )
        .reply
        .unwrap();
    let reconnect_task = &reconnect_tasks["tasks"][0];
    assert_eq!(reconnect_task["state"], "done", "{reconnect_tasks}");
    assert_eq!(reconnect_task["recovery"]["state"], "held", "{reconnect_tasks}");
    let recover = json!({
        "op":"recover-tasks",
        "thread":"parent",
        "group":reconnect_task["group"],
        "revision":reconnect_task["recovery"]["revision"],
        "action":{"kind":"return-results"}
    });
    let recovered = restarted.handle_request(1, true, false, &recover, &mut parent_log);
    let mut result_count = recovered
        .broadcasts
        .iter()
        .filter(|event| event.message["origin"] == "task-result")
        .count();
    let recovered_reply = if let Some(reply) = recovered.reply {
        reply
    } else {
        let (reply, broadcasts) = project_result(&mut restarted, &mut parent_log, 1);
        result_count += broadcasts
            .iter()
            .filter(|event| event.message["origin"] == "task-result")
            .count();
        reply
    };
    assert_eq!(recovered_reply["reply"], "ok", "{recovered_reply}");
    let deadline = Instant::now() + LIMIT;
    while result_count == 0 {
        assert!(Instant::now() < deadline, "missing task result");
        std::thread::sleep(Duration::from_millis(1));
        let returned = restarted.on_wake(&mut parent_log);
        result_count = returned
            .broadcasts
            .iter()
            .filter(|event| event.message["origin"] == "task-result")
            .count();
    }
    assert_eq!(result_count, 1);
    assert_eq!(
        db.query_row("SELECT delivery FROM task_groups WHERE id='group'", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "delivered"
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM turns WHERE thread_id='parent' AND origin='task-result'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    wait_for_project_prompt(&mut restarted, &parent_handle, &mut parent_log, "parent", 4);
    assert!(parent_handle.calls().iter().any(|call| {
        matches!(
            call,
            RecordedCall::SendPrompt { thread_id, turn, text, .. }
                if thread_id == "parent" && *turn == 4 && text.contains("ok-1")
        )
    }));
    let calls_after_recovery = parent_handle.calls();
    let duplicate_recovery = restarted.handle_request(1, true, false, &recover, &mut parent_log);
    let duplicate_reply = if let Some(reply) = duplicate_recovery.reply {
        reply
    } else {
        project_result(&mut restarted, &mut parent_log, 1).0
    };
    assert_eq!(duplicate_reply["reply"], "error", "{duplicate_reply}");
    assert_eq!(parent_handle.calls(), calls_after_recovery);
    finish_turn(&mut restarted, &parent_handle, &mut parent_log, "parent", 4);
    let duplicate = restarted.on_wake(&mut parent_log);
    assert!(
        !duplicate
            .broadcasts
            .iter()
            .any(|event| event.message["origin"] == "task-result")
    );
    let history = restarted
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"resume","thread":"parent"}),
            &mut parent_log,
        )
        .reply
        .unwrap();
    assert!(
        history["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|turn| turn["origin"] == "task-result" && turn["state"] == "done"),
        "{history}"
    );
    restarted.shutdown(&mut parent_log).unwrap();
}

fn reopen_for_goal_retry(mut book: Book) -> Book {
    drop(book.svc);
    let (svc, harness, log, _) = build_with_config(
        &book.state,
        full_capabilities(),
        None,
        HarnessConfig {
            kind: HarnessKind::ClaudeCode,
            ..fake_config()
        },
    );
    book.svc = svc;
    book.harness = harness;
    book.log = log;
    book
}

enum GoalRetry {
    Prompt,
    Session,
    AfterStop,
    InCopy,
    Denied,
    Fresh,
    Handoff,
    Confirm,
    ReadNote,
}

fn goal_session(book: &mut Book, thread: &str, session: &str, afresh: bool, offer: bool) {
    drive_harness_start(&mut book.svc, &mut book.log, thread);
    book.harness.set_session_mode(session, "ask-first");
    book.harness.push_event(HarnessEvent::Initialized);
    book.svc.on_harness_readable(&mut book.log);
    let catalog = offer.then(|| assignment_catalog("writer", &["ask-first"]));
    book.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.into(),
        session_id: session.into(),
        afresh,
        catalog,
        current_model: None,
    });
    book.svc.on_harness_readable(&mut book.log);
}

fn confirm_retry_goal(book: &mut Book, thread: &str, goal: &str) {
    let peer = thread_process(&mut book.svc, &mut book.log, &book.state, thread);
    book.harness.set_process(thread, peer);
    let (auth, session) = mcp_credentials(&book.harness, thread);
    let call = json!({"op":"mcp-call","auth":auth,"session":session,"meta_session":"book",
        "tool":"delegate","arguments":{"key":"review",
            "assignments":[{"instance":"fake","model":"writer","effort":"high","brief":"Check the index."}]}});
    let asked = book
        .svc
        .handle_request_from(40, false, true, Some(peer), &call, &mut book.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    let request = &asked
        .broadcasts
        .iter()
        .find(|event| event.message["event"] == "request")
        .unwrap()
        .message;
    assert!(
        request.to_string().contains(&format!("Goal {goal} · Revision 1")),
        "{request}"
    );
    let page = book.call(book.goals(thread));
    assert_eq!(
        page["status"][goal]["requests"][0]["request"], request["request"],
        "{page}"
    );
    let correct = book.change(
        thread,
        3,
        json!({"kind":"correct","goal":goal,"expected_revision":1,"text":"Leave the index alone."}),
    );
    let changed = book.svc.handle_request(DRAWER, false, false, &correct, &mut book.log);
    let saved = changed.reply.unwrap();
    assert_eq!(saved["reply"], "goal-changed", "{saved}");
    assert!(
        changed
            .broadcasts
            .iter()
            .any(|event| event.message["request"] == request["request"] && event.message["state"] == "withdrawn"),
        "{:?}",
        changed
            .broadcasts
            .iter()
            .map(|event| &event.message)
            .collect::<Vec<_>>()
    );
    let late = book.call(json!({"op":"answer","thread":thread,"request":request["request"],"answer":"once"}));
    assert_eq!(late["reply"], "error", "{late}");
    assert_eq!(book.harness.spawns(), 1);
}

fn retry_read_note(book: &mut Book, thread: &str) -> Value {
    let text = "Use the short index.";
    let kept = book.call(json!({"op":"keep-note","project":book.project,"draft":{"kind":"fact","text":text}}));
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let (auth, session) = mcp_credentials(&book.harness, thread);
    let request = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"find_notes","arguments":{}});
    let found = book
        .svc
        .handle_request(33, false, true, &request, &mut book.log)
        .reply
        .unwrap();
    assert_eq!(found["ok"], true, "{found}");
    let notes: Value = serde_json::from_str(found["text"].as_str().unwrap()).unwrap();
    assert_eq!(notes["notes"][0]["text"], text);
    kept["note"]["note"].clone()
}

fn check_goal_retry(case: GoalRetry) {
    use crate::service_in_process::retry::{account_limit, at_reset, reset_passed};
    let mut book = reopen_for_goal_retry(Book::open());
    let mut first = book.first(1, "Read the index");
    first["mode"] = json!("ask-first");
    let (thread, workspace) = match case {
        GoalRetry::InCopy => book.start_in_copy(first),
        _ => (book.finish_first(first), json!({"type":"root","folder":book.folder})),
    };
    let [goal, other] = book.two_goals(&thread);
    let mut book = reopen_for_goal_retry(book);
    let message = "Look for the backup";
    let mut work = book.goal_work(&thread, &goal, "read-index", message);
    work["workspace"] = workspace;
    let sent = book.call_as(TERMINAL, &work);
    assert_eq!(sent["turn"], 2, "{sent}");
    let at = unix_now() + 3600;
    let failure = account_limit(Some(at));
    let prompted = !matches!(case, GoalRetry::Session);
    let mut read_note = None;
    let pending = matches!(case, GoalRetry::Handoff);
    if prompted {
        goal_session(&mut book, &thread, if pending { "new" } else { "book" }, pending, false);
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
        if matches!(case, GoalRetry::ReadNote) {
            read_note = Some(retry_read_note(&mut book, &thread));
        }
        if matches!(case, GoalRetry::Denied) {
            book.harness.push_event(command_request(&thread, 17));
            let asked = book
                .svc
                .on_harness_readable(&mut book.log)
                .broadcasts
                .into_iter()
                .find(|event| event.message["event"] == "request")
                .unwrap();
            let no = book.call(json!({"op":"answer","thread":thread,"request":asked.message["request"],"answer":"no"}));
            assert_eq!(no["reply"], "ok", "{no}");
        }
        book.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 2,
            outcome: TurnOutcome::Failed(failure),
        });
    } else {
        drive_harness_start(&mut book.svc, &mut book.log, &thread);
        book.harness.push_event(HarnessEvent::Initialized);
        book.svc.on_harness_readable(&mut book.log);
        book.harness.push_event(HarnessEvent::SessionFailed {
            thread_id: thread.clone(),
            turn: 2,
            failure,
            no_models: false,
        });
    }
    book.svc.on_harness_readable(&mut book.log);
    let was_prompted = book
        .db
        .query_row(
            "SELECT prompted FROM turns WHERE thread_id=?1 AND turn_number=2 AND state='failed'",
            [&thread],
            |row| row.get::<_, bool>(0),
        )
        .unwrap();
    assert_eq!(was_prompted, prompted);
    let needs_handoff = |book: &Book| {
        book.db
            .query_row("SELECT needs_handoff FROM threads WHERE id=?1", [&thread], |row| {
                row.get::<_, bool>(0)
            })
            .unwrap()
    };
    assert_eq!(needs_handoff(&book), pending);
    let mut request = at_reset(&thread, 2, at);
    request["retry"]["repeat"] = json!(true);
    let scheduled = book.call_as(TERMINAL, &request);
    let waits = json!({"op":"waits","thread":thread});
    if matches!(case, GoalRetry::Denied) {
        assert_eq!(scheduled["code"], "refused", "{scheduled}");
        assert!(
            scheduled["message"]
                .as_str()
                .unwrap()
                .contains("You declined a request."),
            "{scheduled}"
        );
        assert_eq!(book.call(waits)["waits"], json!([]));
        let history = book.call_as(TERMINAL, &json!({"op":"resume","thread":thread}));
        assert_eq!(history["turns"][1]["retry"]["reset_hold"], "declined", "{history}");
        assert_eq!(history["turns"][1]["failure"]["resets_at"], at);
        return;
    }
    assert_eq!(scheduled["reply"], "ok", "{scheduled}");
    if let Some(note) = read_note {
        let forgotten = book.call(json!({"op":"forget-note","project":book.project,"note":note,"expected_revision":1}));
        assert_eq!(forgotten["reply"], "note-forgotten", "{forgotten}");
    }
    if matches!(case, GoalRetry::AfterStop) {
        assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        let held = book.call(waits.clone())["waits"][0].clone();
        assert_eq!(held["held"], "stop", "{held}");
        assert_eq!(book.call(json!({"op":"end-wait","wait":held["wait"]}))["reply"], "ok");
        let again = book.call_as(TERMINAL, &request);
        assert_eq!(again["reply"], "ok", "{again}");
    }
    drop(reset_passed(&book.state));
    let mut book = reopen_for_goal_retry(book);
    book.svc.on_wake(&mut book.log);
    let waiting = book.call(waits.clone());
    assert!(waiting["waits"][0]["held"].is_null(), "{waiting}");
    let fresh = matches!(case, GoalRetry::Fresh);
    goal_session(
        &mut book,
        &thread,
        if fresh || pending { "new" } else { "book" },
        fresh,
        matches!(case, GoalRetry::Confirm),
    );
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    book.svc.on_wake(&mut book.log);
    assert_eq!(book.call(waits)["waits"], json!([]));
    assert_eq!(send_prompts(&book, &thread), [(3, message.to_owned())]);
    let instruction = format!(
        "The person chose project goal {} at revision 1",
        goal["goal"].as_str().unwrap()
    );
    let calls = book.harness.calls();
    assert!(
        calls.iter().any(|call| matches!(call,
            RecordedCall::SendPrompt { turn: 3, context: Some(context), .. } if context.contains(&instruction)
        )),
        "{calls:?}"
    );
    assert!(
        book.db
            .query_row(
                "SELECT dispatch_attempted AND revision=1 AND goal=?2 AND wake_hold IS NULL
                 FROM goal_turns WHERE thread=?1 AND turn=3",
                [thread.as_str(), goal["goal"].as_str().unwrap()],
                |row| row.get::<_, bool>(0)
            )
            .unwrap()
    );
    if fresh || pending {
        let sibling = other["goal"].as_str().unwrap();
        assert!(
            calls.iter().any(|call| matches!(call,
                RecordedCall::SendPrompt { turn:3, context:Some(context),.. } if context.contains(sibling)
            )),
            "{calls:?}"
        );
        finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        assert!(!needs_handoff(&book));
    }
    if matches!(case, GoalRetry::Confirm) {
        confirm_retry_goal(&mut book, &thread, goal["goal"].as_str().unwrap());
    }
}

#[test]
fn usage_limit_reset_preserves_chosen_goal_on_delegation_and_withdraws_it_after_a_correction() {
    check_goal_retry(GoalRetry::Confirm);
}

#[test]
fn usage_limit_reset_delivers_all_open_goals_to_a_fresh_session() {
    check_goal_retry(GoalRetry::Fresh);
}

#[test]
fn usage_limit_reset_delivers_a_pending_goal_handoff_when_the_session_resumes() {
    check_goal_retry(GoalRetry::Handoff);
}

#[test]
fn usage_limit_reset_never_treats_the_retry_label_as_a_plan_using_a_forgotten_note() {
    check_goal_retry(GoalRetry::ReadNote);
}

#[test]
fn usage_limit_reset_resends_a_prompted_goal_message_once_after_restart() {
    check_goal_retry(GoalRetry::Prompt);
}

#[test]
fn usage_limit_reset_resends_a_prompted_goal_message_in_the_project_copy() {
    check_goal_retry(GoalRetry::InCopy);
}

#[test]
fn usage_limit_reset_after_stop_and_cancel_retries_the_chosen_goal_after_restart() {
    check_goal_retry(GoalRetry::AfterStop);
}

#[test]
fn usage_limit_reset_delivers_goal_instructions_after_session_start_failed() {
    check_goal_retry(GoalRetry::Session);
}

#[test]
fn usage_limit_reset_refuses_to_schedule_a_goal_after_the_person_denied_a_request() {
    check_goal_retry(GoalRetry::Denied);
}

#[test]
fn usage_limit_a_new_message_supersedes_a_goal_held_retry_even_after_restart() {
    use crate::service_in_process::retry::{account_limit, at_reset};
    for restart in [false, true] {
        let mut book = Book::open();
        let thread = book.idle();
        let [first, second] = book.two_goals(&thread);
        let work = book.goal_work(&thread, &first, "read-index", "Look for the backup");
        let sent = book.call_as(TERMINAL, &work);
        assert_eq!(sent["turn"], 2, "{sent}");
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
        let at = unix_now() + 3600;
        book.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 2,
            outcome: TurnOutcome::Failed(account_limit(Some(at))),
        });
        book.svc.on_harness_readable(&mut book.log);
        let mut request = at_reset(&thread, 2, at);
        request["retry"]["repeat"] = json!(true);
        let scheduled = book.call_as(TERMINAL, &request);
        assert_eq!(scheduled["reply"], "ok", "{scheduled}");
        let stop = book.change(
            &thread,
            3,
            json!({"kind":"stop","goal":first["goal"],"expected_revision":1}),
        );
        let stopped = book.call(stop);
        assert_eq!(stopped["goal"]["state"], "stopped", "{stopped}");
        let waits = json!({"op":"waits","thread":thread});
        let held = book.call(waits.clone());
        assert_eq!(held["waits"][0]["held"], "goal", "{held}");
        assert_eq!(held["waits"][0]["retry_turn"], 2);
        if restart {
            drop(book.svc);
            let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
            book.svc = svc;
            book.harness = harness;
            book.log = log;
            book.svc.on_wake(&mut book.log);
        }
        let next = book.goal_work(&thread, &second, "compare", "Compare the copies");
        let reply = book.call_as(TERMINAL, &next);
        assert_eq!(reply["reply"], "sent", "{reply}");
        assert_eq!(book.call(waits)["waits"], json!([]));
    }
}

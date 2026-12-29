use super::*;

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
    let mut book = Book::open();
    let initialized = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&book.folder)
        .status()
        .expect("initialize the disposable repository");
    assert!(initialized.success());
    let chapter = book.folder.join("chapter.md");
    std::fs::write(&chapter, "before\n").unwrap();

    let thread = book.idle();
    let [references, ending] = book.two_goals(&thread);
    let dependency_goal = book.call(book.change(
        &thread,
        3,
        json!({"kind":"add","turn":1,"text":"Record the dependency"}),
    ))["goal"]
        .clone();

    let mut ordinary_request = book.first(6, "Inspect the independent notes");
    ordinary_request.as_object_mut().unwrap().remove("conversation");
    let ordinary_sent = book.call_as(DRAWER, &ordinary_request);
    assert_eq!(ordinary_sent["reply"], "sent", "{ordinary_sent}");
    assert_ne!(ordinary_sent["thread"], thread);
    let ordinary_thread = ordinary_sent["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        &ordinary_thread,
        "ordinary",
        "ask-first",
    );
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &ordinary_thread, 1);

    let manuscript = book.dir.0.join("Manuscript");
    let second_project = book.call(json!({"op":"open-project","path":manuscript,"create":true}))["project"].clone();
    std::fs::write(manuscript.join("draft.md"), "manuscript\n").unwrap();

    let first = book.goal_work(&thread, &references, "g9-first", "Check the references");
    let first_sent = book.call_as(TERMINAL, &first);
    assert_eq!(first_sent["turn"], 2, "{first_sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);

    let second = book.goal_work(&thread, &ending, "g9-second", "Prepare the ending");
    let second_queued = book.call_as(DRAWER, &second);
    assert_eq!(second_queued["reply"], "draft-resolved", "{second_queued}");
    let overlap = book.goal_work(&thread, &references, "g9-overlap", "Check the references again");
    let overlap_queued = book.call_as(TERMINAL, &overlap);
    assert_eq!(overlap_queued["reply"], "queued", "{overlap_queued}");
    let dependency = book.goal_work(
        &thread,
        &dependency_goal,
        "g9-dependency",
        "Record the dependency after the references",
    );
    let dependency_queued = book.call_as(TERMINAL, &dependency);
    assert_eq!(dependency_queued["reply"], "queued", "{dependency_queued}");
    let fifth = book.goal_work(&thread, &ending, "g9-fifth", "Prepare the appendix");
    let fifth_queued = book.call_as(TERMINAL, &fifth);
    assert_eq!(fifth_queued["reply"], "queued", "{fifth_queued}");

    let manuscript_request = json!({
        "op":"send", "project":second_project, "conversation":second_project,
        "cwd":manuscript, "draft_key":"g9-manuscript-draft", "text":"Independent manuscript notes"
    });
    let manuscript_sent = book.call_as(TERMINAL, &manuscript_request);
    assert_eq!(manuscript_sent["reply"], "sent", "{manuscript_sent}");
    assert_ne!(manuscript_sent["thread"], thread);
    let manuscript_thread = manuscript_sent["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        &manuscript_thread,
        "manuscript",
        "ask-first",
    );
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &manuscript_thread, 1);

    let correction = book.change(
        &thread,
        7,
        json!({"kind":"correct","goal":references["goal"],"expected_revision":1,
               "text":"Check the references and keep the original"}),
    );
    let corrected = book
        .svc
        .handle_request(DRAWER, false, false, &correction, &mut book.log);
    let corrected_goal = corrected.reply.unwrap();
    assert_eq!(corrected_goal["goal"]["revision"], 2, "{corrected_goal}");
    assert_eq!(corrected_goal["goal"]["routes"][0]["review"], true, "{corrected_goal}");
    let dropped: Vec<_> = corrected
        .broadcasts
        .iter()
        .filter(|event| event.message["event"] == "queued" && event.message["state"] == "dropped")
        .map(|event| event.message["queued"].clone())
        .collect();
    assert_eq!(dropped, [overlap_queued["queued"].clone()]);
    assert_eq!(book.call_as(TERMINAL, &overlap)["reply"], "error");

    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    assert_eq!(repeat_wait(&mut book, &thread)["ok"], true);
    let stop = book.change(
        &thread,
        8,
        json!({"kind":"stop","goal":ending["goal"],"expected_revision":1}),
    );
    let stopped = book.svc.handle_request(DRAWER, false, false, &stop, &mut book.log);
    let stopped_goal = stopped.reply.unwrap();
    assert_eq!(stopped_goal["goal"]["state"], "stopped", "{stopped_goal}");
    let stopped_dropped: Vec<_> = stopped
        .broadcasts
        .iter()
        .filter(|event| event.message["event"] == "queued" && event.message["state"] == "dropped")
        .map(|event| event.message["queued"].clone())
        .collect();
    assert_eq!(stopped_dropped, [fifth_queued["queued"].clone()]);
    assert_eq!(
        send_prompts(&book, &thread),
        [(2, "Check the references".into()), (3, "Prepare the ending".into()),]
    );
    assert!(
        book.harness
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { session_id } if session_id == "book"))
    );
    let wait_state = book
        .db
        .query_row(
            "SELECT held,pending IS NULL FROM waits WHERE thread_id=?1",
            [&thread],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .unwrap();
    assert_eq!(wait_state, ("goal".into(), true));
    notify(&mut book.svc, &mut book.log, "Editor");
    let wake = book.svc.on_wake(&mut book.log);
    assert!(wake.broadcasts.iter().all(|event| event.message["origin"] != "wait"));
    assert!(
        !book
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );

    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 3,
        outcome: TurnOutcome::Stopped,
    });
    book.svc.on_harness_readable(&mut book.log);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 4);
    book.harness.push_event(command_request(&thread, 77));
    let effects = book.svc.on_harness_readable(&mut book.log);
    let request_id = effects
        .broadcasts
        .iter()
        .find(|event| event.message["event"] == "request")
        .and_then(|event| event.message["request"].as_str())
        .expect("the drawer receives the real decision")
        .to_owned();
    book.harness.push_event(HarnessEvent::TextChunk {
        thread_id: ordinary_thread.clone(),
        text: "independent-progress".into(),
    });
    book.svc.on_harness_readable(&mut book.log);
    let misplaced = book.call_as(
        DRAWER,
        &json!({"op":"answer","thread":ordinary_thread,"request":request_id,"answer":"once"}),
    );
    assert_eq!(misplaced["reply"], "error", "{misplaced}");
    assert!(permission_answers(&book.harness).is_empty());
    let answered = book.call_as(
        DRAWER,
        &json!({"op":"answer","thread":thread,"request":request_id,"answer":"once"}),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    assert_eq!(permission_answers(&book.harness), [(77, Some("once".into()))]);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &ordinary_thread, 1);

    book.svc.on_peer_gone(DRAWER);
    book.svc.on_peer_gone(TERMINAL);
    drop(book.svc);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;

    let restarted_wait = book
        .db
        .query_row(
            "SELECT held,pending IS NULL FROM waits WHERE thread_id=?1",
            [&thread],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .unwrap();
    assert_eq!(restarted_wait, ("goal".into(), true));
    notify(&mut book.svc, &mut book.log, "Editor");
    let restart_wake = book.svc.on_wake(&mut book.log);
    assert!(
        restart_wake
            .broadcasts
            .iter()
            .all(|event| event.message["origin"] != "wait")
    );
    assert!(
        !book
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    assert_eq!(book.harness.spawns(), 0);

    std::fs::write(&chapter, "after\n").unwrap();

    let post_restart = json!({
        "op":"send", "project":book.project, "conversation":book.project, "cwd":book.folder,
        "draft_key":"g9-post-restart", "workspace":{"type":"root","folder":book.folder},
        "expected_mode":"ask-first", "text":"Confirm the changed chapter"
    });
    assert_eq!(book.call_as(TERMINAL, &correction)["replayed"], true);
    assert_eq!(book.call_as(DRAWER, &stop)["replayed"], true);
    assert_eq!(book.call_as(TERMINAL, &first)["thread"], thread);
    assert_eq!(book.call_as(DRAWER, &second)["thread"], thread);
    assert_eq!(book.call_as(TERMINAL, &dependency)["thread"], thread);
    let ordinary_receipt = book.call_as(DRAWER, &ordinary_request);
    assert_eq!(ordinary_receipt["code"], "refused", "{ordinary_receipt}");
    let ordinary_resolved = book.call(json!({"op":"resolve-draft","key":ordinary_request["draft_key"]}));
    assert_eq!(ordinary_resolved["thread"], ordinary_thread, "{ordinary_resolved}");
    assert_eq!(book.call_as(TERMINAL, &overlap)["reply"], "error");
    assert_eq!(book.call_as(DRAWER, &fifth)["reply"], "error");
    let manuscript_receipt = book.call_as(DRAWER, &manuscript_request);
    assert_eq!(manuscript_receipt["thread"], manuscript_thread, "{manuscript_receipt}");

    let resumed = book.call_as(TERMINAL, &json!({"op":"resume","thread":thread}));
    assert_eq!(resumed["reply"], "resumed", "{resumed}");
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 4);
    assert_eq!(resumed["turns"][2]["state"], "stopped", "{resumed}");
    assert_eq!(resumed["turns"][3]["state"], "interrupted", "{resumed}");
    assert_eq!(resumed["cwd"], json!(book.folder), "{resumed}");
    let post_sent = book.call_as(TERMINAL, &post_restart);
    assert_eq!(post_sent["turn"], 5, "{post_sent}");
    drive_init_and_session(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        &thread,
        "book-reconnect",
        "ask-first",
    );
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
    std::fs::write(&chapter, "final\n").unwrap();
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
    let deadline = Instant::now() + LIMIT;
    loop {
        let effects = book.svc.on_wake(&mut book.log);
        if effects
            .broadcasts
            .iter()
            .any(|event| event.message["event"] == "turn-changes" && event.message["turn"] == 5)
        {
            break;
        }
        assert!(Instant::now() < deadline, "missing changes for turn 5");
        std::thread::yield_now();
    }
    assert_eq!(book.call_as(TERMINAL, &post_restart)["thread"], thread);
    let changes = book.call(json!({"op":"read-changes","thread":thread,"turn":5}));
    assert_eq!(changes["files"][0]["path"], "chapter.md", "{changes}");
    assert_eq!(changes["files"][0]["kind"], "modified", "{changes}");
    let history = book.call_as(TERMINAL, &json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"].as_array().unwrap().len(), 5);
    assert_eq!(history["turns"][3]["state"], "interrupted", "{history}");
    assert_eq!(history["turns"][4]["changes"]["files"], 1, "{history}");
    let ordinary_resumed = book.call_as(DRAWER, &json!({"op":"resume","thread":ordinary_thread}));
    assert_eq!(ordinary_resumed["turns"].as_array().unwrap().len(), 1);
    assert_eq!(ordinary_resumed["turns"][0]["state"], "done");
    let manuscript_reply = book.call_as(TERMINAL, &json!({"op":"resume","thread":manuscript_thread}));
    assert_eq!(manuscript_reply["cwd"], json!(manuscript), "{manuscript_reply}");
    assert_eq!(manuscript_reply["turns"].as_array().unwrap().len(), 1);
    assert_eq!(manuscript_reply["turns"][0]["state"], "interrupted");
    assert_eq!(manuscript_reply["turns"][0]["message"], "Independent manuscript notes");

    let goals = book.call(book.goals(&thread));
    assert_eq!(goals["goals"].as_array().unwrap().len(), 3, "{goals}");
    assert_eq!(goals["goals"][0]["revision"], 2, "{goals}");
    assert_eq!(goals["goals"][0]["state"], "open", "{goals}");
    assert_eq!(goals["goals"][1]["state"], "stopped", "{goals}");
    assert_eq!(goals["goals"][2]["revision"], 1, "{goals}");
    assert_eq!(goals["goals"][2]["state"], "open", "{goals}");
    assert_eq!(
        book.db
            .query_row("SELECT count(*) FROM goal_revisions", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        5
    );
    let messages = history["turns"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|turn| turn["message"].as_str())
        .collect::<Vec<_>>();
    for text in [
        "Check the references",
        "Prepare the ending",
        "Record the dependency after the references",
    ] {
        assert_eq!(messages.iter().filter(|message| message == &&text).count(), 1);
    }
    assert!(!messages.iter().any(|message| message.contains("again")));
    assert!(!messages.iter().any(|message| message.contains("appendix")));
}

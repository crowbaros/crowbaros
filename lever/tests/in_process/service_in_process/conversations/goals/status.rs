use super::*;

fn working_goal() -> (Book, String, Value) {
    let mut book = Book::open();
    let thread = book.idle();
    let [goal, _] = book.two_goals(&thread);
    let start = book.goal_work(&thread, &goal, "working", "Check references");
    assert_eq!(book.call_as(TERMINAL, &start)["turn"], 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    (book, thread, goal)
}

#[test]
fn goal_status_the_project_hears_about_both_desktop_asks_and_each_answer_on_one_thread() {
    use crate::common::fake_root_helper::{Answer, FakeRootHelper};
    use std::sync::mpsc;
    let (mut book, thread, goal) = working_goal();
    let (first, one) = mpsc::channel();
    let (second, two) = mpsc::channel();
    let mut answers = [one, two].into_iter();
    let root = FakeRootHelper::spawn(&book.dir.0.join("asks.sock"), move |_| {
        Answer::Hold(answers.next().unwrap())
    });
    book.svc.set_root_helper_socket(root.path.clone());
    let (auth, session) = mcp_credentials(&book.harness, &thread);
    let call =
        json!({"op":"mcp-call","tool":"run_as_root","auth":auth,"session":session,"arguments":{"argv":["true"]}});
    let query = book.goals(&thread);
    let check = |book: &mut Book, count: usize| {
        let page = book.call(query.clone());
        let row = &page["status"][goal["goal"].as_str().unwrap()];
        assert_eq!(row["desktop_asks"].as_array().map_or(0, Vec::len), count, "{row}");
        assert_eq!(row["kind"] == "decision", count != 0);
        let list = book.call_as(TERMINAL, &json!({"op":"decisions","version":1}));
        let items = list["decisions"].as_array().unwrap();
        assert_eq!(items.len(), count);
        for item in items {
            assert_eq!(item["link"]["thread"], thread);
            assert_eq!(item["link"]["target"]["kind"], "desktop-ask");
            assert_eq!(item["goal"]["goal"], goal["goal"]);
            assert_eq!(item["reason"], "desktop-ask");
        }
        assert!(!list.to_string().contains("argv"));
        assert!(!list.to_string().contains("run_as_root"));
    };
    let changed = json!({"event":"goals-changed","version":1,"project":book.project,"thread":thread});
    let mut notices = Vec::new();
    for count in [1, 2] {
        let outcome = book
            .svc
            .handle_request(20 + count as u64, false, true, &call, &mut book.log);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        root.wait_for_requests(count);
        check(&mut book, count);
        notices.push(outcome.broadcasts.iter().any(|b| b.message == changed));
    }
    let (finish, active) = mpsc::channel();
    for (send, answer, count) in [
        (first, Answer::Begin(Box::new(Answer::Hold(active))), 1),
        (second, Answer::No, 0),
    ] {
        send.send(answer).unwrap();
        let deadline = Instant::now() + LIMIT;
        let mut noticed = false;
        loop {
            let events = book.svc.on_wake(&mut book.log);
            noticed |= events.broadcasts.iter().any(|b| b.message == changed);
            if book
                .db
                .query_row("SELECT count(*) FROM root_asks", [], |row| row.get::<_, i64>(0))
                .unwrap()
                == count as i64
            {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        check(&mut book, count);
        notices.push(noticed);
    }
    finish.send(Answer::Stopped).unwrap();
    assert_eq!(notices, [true; 4]);
}

fn working_child() -> (Book, String, Value, String) {
    let (mut book, thread, goal) = working_goal();
    catalog::read_catalog(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        book.folder.to_str().unwrap(),
        "example",
        "high",
    );
    let group = json!({"op":"delegate","thread":thread,"turn":2,"key":"check","assignments":[
        {"instance":"fake","model":"example","effort":"high","brief":"Check this."}]});
    let given = book
        .svc
        .handle_request(31, true, false, &group, &mut book.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut book.svc, &mut book.log, 31));
    assert_eq!(given["reply"], "delegated", "{given}");
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    book.harness.set_session_effort(
        "child",
        EffortSelector {
            current: "high".into(),
            options: vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }],
        },
    );
    drive_init_and_session(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        &child,
        "child",
        "ask-first",
    );
    composer_delegate::drive_turn_prompt(&mut book.svc, &book.harness, &mut book.log, &child, 1);
    (book, thread, goal, child)
}

#[test]
fn goal_handoff_recovery_a_fresh_session_without_modes_cannot_take_a_live_assignment_on_the_same_instance() {
    let (mut book, thread, _, child) = working_child();
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.mark_exited(&thread);
    book.svc.on_wake(&mut book.log);
    book.harness.stop_reporting_modes();
    book.harness.take_calls();
    let sent = book.call(json!({"op":"send","thread":thread,"text":"How is the review going?"}));
    assert_eq!(sent["turn"], 3, "{sent}");
    drive_harness_start(&mut book.svc, &mut book.log, &thread);
    book.harness.push_event(HarnessEvent::Initialized);
    book.svc.on_harness_readable(&mut book.log);
    book.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "unconfirmed".into(),
        afresh: true,
        catalog: None,
        current_model: None,
    });
    book.svc.on_harness_readable(&mut book.log);
    let deadline = Instant::now() + LIMIT;
    loop {
        book.svc.on_wake(&mut book.log);
        assert!(
            !book
                .harness
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
        );
        let parent = book.call(json!({"op":"resume","thread":thread}));
        let turn = &parent["turns"][2];
        if turn["state"] != "working" {
            assert_eq!(turn["state"], "failed", "{turn}");
            break;
        }
        assert!(Instant::now() < deadline, "missing access check");
        std::thread::yield_now();
    }
    let tasks = book.call(json!({"op":"tasks","thread":thread}));
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(tasks["tasks"][0]["child"]["thread"], child);
    assert_eq!(tasks["tasks"][0]["state"], "working");
    assert_eq!(
        book.call(json!({"op":"resume","thread":child}))["turns"][0]["state"],
        "working"
    );
}

fn note_lookup(assigned: bool) {
    let (mut book, thread, goal, caller) = if assigned {
        working_child()
    } else {
        let (book, thread, goal) = working_goal();
        (book, thread.clone(), goal, thread)
    };
    let marker = "River names use the atlas index";
    let kept = book.call(json!({"op":"keep-note","project":book.project,"draft":{"kind":"fact","text":marker}}));
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let note = &kept["note"]["note"];
    let (auth, session) = mcp_credentials(&book.harness, &caller);
    let mut lookup =
        json!({"op":"mcp-call","tool":"find_notes","auth":auth,"session":session,"arguments":{"search":"atlas"}});
    if !assigned {
        book.harness.register_subagent("helper", None);
        book.harness.push_event(task_helper(&caller, "working"));
        book.svc.on_harness_readable(&mut book.log);
        lookup["meta_session"] = json!("helper");
    }
    let result = book
        .svc
        .handle_request(33, false, true, &lookup, &mut book.log)
        .reply
        .unwrap();
    assert_eq!(result["ok"], true, "{result}");
    let found: Value = serde_json::from_str(result["text"].as_str().unwrap()).unwrap();
    assert_eq!(found["notes"][0]["text"], marker);
    if !assigned {
        book.harness.push_event(task_helper(&caller, "done"));
    }
    book.harness.push_event(HarnessEvent::TextChunk {
        thread_id: caller.clone(),
        text: marker.into(),
    });
    let turn = if assigned { 1 } else { 2 };
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &caller, turn);
    let visible = book.call(book.goals(&thread));
    let forgotten = book.call(json!({"op":"forget-note","project":book.project,"note":note,"expected_revision":1}));
    assert_eq!(forgotten["reply"], "note-forgotten", "{forgotten}");
    let page = book.call(book.goals(&thread));
    let key = goal["goal"].as_str().unwrap();
    let status = &page["status"][key];
    assert_eq!(status["result"]["thread"], caller);
    assert_eq!(status["result"]["turn"], turn);
    assert!(status["result"].get("excerpt").is_none(), "{status}");
    assert!(!page.to_string().contains(marker) && !page.to_string().contains(note.as_str().unwrap()));
    assert_eq!(visible["status"][key]["evidence"][0]["note"], *note);
    let evidence = &status["evidence"][0];
    assert_eq!(evidence["thread"], caller);
    assert_eq!(evidence["turn"], turn);
    assert_eq!(evidence["state"], "unavailable");
}

#[test]
fn goal_handoff_an_assigned_read_cannot_leave_a_forgotten_note_in_the_result() {
    note_lookup(true);
}

#[test]
fn goal_handoff_a_native_helper_read_cannot_leave_a_forgotten_note_in_the_result() {
    note_lookup(false);
}

#[test]
fn project_capacity_stop_all_refreshes_the_goal_while_the_desktop_helper_is_unavailable() {
    use crate::common::fake_root_helper::{Answer, FakeRootHelper};
    use std::sync::mpsc;
    let (mut book, thread, goal) = working_goal();
    let (_send, hold) = mpsc::channel();
    let mut replies = Some(hold);
    let root = FakeRootHelper::spawn(&book.dir.0.join("approval.sock"), move |_| {
        Answer::Hold(replies.take().unwrap())
    });
    book.svc.set_root_helper_socket(root.path.clone());
    let (auth, session) = mcp_credentials(&book.harness, &thread);
    let ask = json!({"op":"mcp-call","tool":"run_as_root","auth":auth,"session":session,"arguments":{"argv":["true"]}});
    let asked = book.svc.handle_request(81, false, true, &ask, &mut book.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    root.wait_for_requests(1);
    drop(book.svc);
    root.wait_for_withdrawn(1);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;
    book.svc.set_root_helper_socket(book.dir.0.join("offline.sock"));
    book.svc.on_wake(&mut book.log);
    let query = book.goals(&thread);
    let before = book.call(query.clone());
    let key = goal["goal"].as_str().unwrap();
    assert_eq!(before["status"][key]["kind"], "decision", "{before}");
    let archive = json!({"op":"preview-project-archive","project":book.project});
    let pending = book.call(archive.clone());
    assert_eq!(pending["requests"], 1, "{pending}");
    book.db
        .execute_batch(
            "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let change = json!({"event":"goals-changed","version":1,"project":book.project,"thread":thread});
    let stop = json!({"op":"stop-all"});
    let withdrawn = book.svc.handle_request(TERMINAL, true, false, &stop, &mut book.log);
    let failed = withdrawn.reply.unwrap();
    assert_eq!(failed["code"], "storage-error", "{failed}");
    let refreshed = withdrawn
        .broadcasts
        .iter()
        .filter(|event| event.message == change)
        .count();
    let decisions = book.call_as(TERMINAL, &json!({"op":"decisions","version":1}));
    assert_eq!(decisions["decisions"], json!([]), "{decisions}");
    let after = book.call(query.clone());
    assert_eq!(after["idle"], false, "{after}");
    assert_ne!(after["status"][key]["kind"], "decision", "{after}");
    assert_eq!(refreshed, 1);
    let blocked = book.call(archive.clone());
    assert_eq!(blocked["code"], "project-error", "{blocked}");
    assert!(blocked["revision"].is_null());
    book.db.execute_batch("DROP TRIGGER deny_retirement").unwrap();
    let saved = book.svc.on_wake(&mut book.log);
    let ready = book.call(query);
    assert_eq!(ready["idle"], true, "{ready}");
    assert_eq!(
        saved.broadcasts.iter().filter(|event| event.message == change).count(),
        1
    );
    let again = book.svc.on_wake(&mut book.log);
    assert!(again.broadcasts.iter().all(|event| event.message != change));
    let cleared = book.call(archive);
    assert_eq!(cleared["requests"], 0, "{cleared}");
    assert_ne!(pending["revision"], cleared["revision"]);
    assert_eq!(book.harness.spawns(), 0);
}

#[test]
fn project_capacity_finishing_is_available_when_an_attached_side_saves_its_stop() {
    recover_side_question(false);
}

#[test]
fn project_capacity_attached_side_recovery_after_an_unreadable_question_refreshes_finish() {
    recover_side_question(true);
}

fn recover_side_question(unreadable: bool) {
    use crate::common::fake_root_helper::{Answer, FakeRootHelper};
    use std::sync::mpsc;
    let mut book = Book::open();
    let parent = book.idle();
    let [first, _] = book.two_goals(&parent);
    let side = book.working_side(&parent);
    let (_send, hold) = mpsc::channel();
    let mut replies = Some(hold);
    let root = FakeRootHelper::spawn(&book.dir.0.join("side.sock"), move |_| {
        Answer::Hold(replies.take().unwrap())
    });
    book.svc.set_root_helper_socket(root.path.clone());
    let (auth, session) = mcp_credentials(&book.harness, &side);
    let ask = json!({"op":"mcp-call","tool":"run_as_root","auth":auth,"session":session,"arguments":{"argv":["true"]}});
    let asked = book.svc.handle_request(81, false, true, &ask, &mut book.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    root.wait_for_requests(1);
    let (interrupt, restore) = if unreadable {
        (
            "ALTER TABLE root_asks RENAME TO parked",
            "ALTER TABLE parked RENAME TO root_asks",
        )
    } else {
        (
            "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
            "DROP TRIGGER deny_retirement",
        )
    };
    book.db.execute_batch(interrupt).unwrap();
    let stopped = book.call_as(TERMINAL, &json!({"op":"stop","thread":side}));
    assert_eq!(stopped["code"], "storage-error", "{stopped}");
    root.wait_for_withdrawn(1);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &side, 1);
    let query = book.goals(&parent);
    if !unreadable {
        let before = book.call(query.clone());
        assert_eq!(before["idle"], false, "{before}");
    }
    let change = json!({"event":"goals-changed","version":1,"project":book.project,"thread":parent});
    book.db.execute_batch(restore).unwrap();
    let saved = book.svc.on_wake(&mut book.log);
    let after = book.call(query);
    assert_eq!(after["idle"], true, "{after}");
    assert_eq!(
        saved.broadcasts.iter().filter(|event| event.message == change).count(),
        1
    );
    assert!(
        saved
            .broadcasts
            .iter()
            .filter(|event| event.message["event"] == "goals-changed")
            .all(|event| event.message == change)
    );
    let finish = book.change(
        &parent,
        3,
        json!({"kind":"finish","goal":first["goal"],"expected_revision":1}),
    );
    let finished = book.call(finish);
    assert_eq!(finished["goal"]["state"], "finished", "{finished}");
}

#[test]
fn project_capacity_an_unanswered_desktop_request_holds_one_place_until_execution() {
    desktop_execution(false);
}

#[test]
fn project_capacity_a_running_desktop_act_has_no_answer_due_when_the_delete_is_delayed() {
    desktop_execution(true);
}

fn desktop_execution(delayed: bool) {
    use crate::common::fake_root_helper::{Answer, FakeRootHelper};
    use std::sync::mpsc;
    let (mut book, thread, goal, child) = working_child();
    let (answer, hold) = mpsc::channel();
    let mut replies = Some(hold);
    let root = FakeRootHelper::spawn(&book.dir.0.join("approval.sock"), move |_| {
        Answer::Hold(replies.take().unwrap())
    });
    book.svc.set_root_helper_socket(root.path.clone());
    let (auth, session) = mcp_credentials(&book.harness, &child);
    let call = json!({"op":"mcp-call","tool":"run_as_root","auth":auth,"session":session,
        "arguments":{"argv":["true","protected-argument"]}});
    let query = book.goals(&thread);
    let outcome = book.svc.handle_request(81, false, true, &call, &mut book.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    root.wait_for_requests(1);
    let before = book.call(query.clone());
    let decisions = json!({"op":"decisions","version":1});
    let initial = book.call_as(TERMINAL, &decisions);
    let items = initial["decisions"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["link"]["thread"], child);
    assert_eq!(item["link"]["target"]["kind"], "desktop-ask");
    assert_eq!(item["goal"]["goal"], goal["goal"]);
    assert!(!initial.to_string().contains("protected-argument"));
    let archive = json!({"op":"preview-project-archive","project":book.project});
    let pending = book.call(archive.clone());
    assert_eq!(pending["requests"], 1, "{pending}");
    if delayed {
        book.db
            .execute_batch(
                "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
    }
    let (finish, active) = mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    let deadline = Instant::now() + LIMIT;
    let after = loop {
        book.svc.on_wake(&mut book.log);
        let page = book.call(query.clone());
        if page["capacity"]["running"] == 1 {
            break page;
        }
        assert!(Instant::now() < deadline, "{page}");
        std::thread::yield_now();
    };
    assert_eq!(
        book.db
            .query_row("SELECT count(*) FROM root_asks", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        i64::from(delayed)
    );
    let running = book.call_as(TERMINAL, &decisions);
    assert_eq!(running["decisions"], json!([]), "{running}");
    let retired = book.call(archive.clone());
    assert_eq!(retired["requests"], 0, "{retired}");
    assert_ne!(pending["revision"], retired["revision"]);
    if delayed {
        book.db.execute_batch("DROP TRIGGER deny_retirement").unwrap();
        book.svc.on_wake(&mut book.log);
        assert_eq!(
            book.db
                .query_row("SELECT count(*) FROM root_asks", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(book.call(query)["capacity"]["running"], 1);
        let cleared = book.call(archive);
        assert_eq!(cleared["requests"], 0, "{cleared}");
        assert_ne!(retired["revision"], cleared["revision"]);
    }
    finish.send(Answer::Stopped).unwrap();
    let row = &after["status"][goal["goal"].as_str().unwrap()];
    assert_ne!(row["kind"], "decision", "{row}");
    assert!(row["desktop_asks"].as_array().is_none_or(Vec::is_empty));
    assert_eq!(
        before["status"][goal["goal"].as_str().unwrap()]["kind"],
        "decision",
        "{before}"
    );
    let capacity = &before["capacity"];
    assert_eq!(capacity["running"], 0, "{capacity}");
    assert_eq!(capacity["waiting"], 1);
    assert_eq!(capacity["waiting_with_place"], 1);
    assert_eq!(
        capacity["tasks"][0]["waiting_for"],
        "Holding a project place · Waiting for you"
    );
    assert!(!capacity.to_string().contains("protected-argument"));
    assert_eq!(after["capacity"]["running"], 1, "{after}");
    assert_eq!(after["capacity"]["waiting"], 0);
}

#[test]
fn goal_status_a_late_file_comparison_notifies_the_owning_conversation() {
    let (mut book, thread, goal, child) = working_child();
    let changed = json!({"event":"goals-changed","version":1,"project":book.project,"thread":thread});
    std::fs::write(book.folder.join("index.txt"), "River · 4\n").unwrap();
    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: child.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut events = book.svc.on_harness_readable(&mut book.log);
    loop {
        if let Some(comparison) = events
            .broadcasts
            .iter()
            .find(|b| b.thread_id == child && b.message["event"] == "turn-changes")
        {
            assert_eq!(comparison.message["changes"]["files"], 1);
            assert!(
                events.broadcasts.iter().any(|b| b.message == changed),
                "missing goal update"
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline, "missing comparison");
        std::thread::sleep(Duration::from_millis(1));
        events = book.svc.on_wake(&mut book.log);
    }
    let page = book.call(book.goals(&thread));
    let diff = &page["status"][goal["goal"].as_str().unwrap()]["changes"];
    assert_eq!(diff["thread"], child, "{page}");
    assert_eq!(diff["files"], 1);
}

#[test]
fn goal_status_a_check_in_an_unvisited_child_updates_the_parent_before_the_turn_ends() {
    let (mut book, thread, goal, child) = working_child();
    let query = book.goals(&thread);
    let changed = json!({"event":"goals-changed","version":1,"project":book.project,"thread":thread});
    let mut notices = Vec::new();
    for (call, kind, title, state) in [
        ("read", "read", "Read the draft", "done"),
        ("look", "command", "ls", "working"),
        ("look", "command", "ls", "done"),
        ("copy", "command", "cp draft backup", "background"),
        ("copy", "command", "cp draft backup", "done"),
        ("check", "command", "cargo test", "working"),
        ("check", "command", "cargo test", "failed"),
        ("check", "command", "git status", "done"),
        ("check", "command", "git diff", "done"),
        ("check", "command", "pytest", "done"),
        ("check", "read", "pytest", "done"),
    ] {
        let start = call == "read" || matches!(state, "background" | "working");
        book.harness.push_event(HarnessEvent::Act {
            thread_id: child.clone(),
            harness_call_id: call.into(),
            is_new: start,
            kind: Some(kind.into()),
            title: Some(title.into()),
            state: Some(state.into()),
            detail: None,
        });
        let events = book.svc.on_harness_readable(&mut book.log);
        notices.push(events.broadcasts.iter().any(|b| b.message == changed));
        let page = book.call(query.clone());
        let row = &page["status"][goal["goal"].as_str().unwrap()];
        if kind == "command" && matches!(title, "cargo test" | "pytest") {
            assert_eq!(row["check"]["thread"], child, "{row}");
            assert_eq!(row["check"]["state"], state);
        } else {
            assert!(row.get("check").is_none());
        }
    }
    assert_eq!(
        notices,
        [false, false, false, true, true, true, true, true, false, true, true]
    );
}

fn open(book: &Book, thread: &str, goal: &Value, turn: u64, target: Value) -> Value {
    json!({
        "op":"open-goal-source", "version":1, "request":7, "project":book.project, "thread":thread,
        "goal":goal["goal"], "revision":goal["revision"], "link":{"thread":thread,"turn":turn,"target":target}
    })
}

#[test]
fn a_project_answer_cannot_approve_its_delegates_request_or_replace_the_owners_decision() {
    let (mut book, thread, goal, child) = working_child();
    book.harness.take_calls();
    book.harness.push_event(command_request(&child, 83));
    let effects = book.svc.on_harness_readable(&mut book.log);
    let request = effects
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request" && b.message["state"] == "waiting")
        .unwrap()
        .message["request"]
        .clone();
    let query = json!({"op":"decisions","version":1});
    let listed = book.call_as(TERMINAL, &query);
    assert_eq!(listed, book.call_as(DRAWER, &query));
    let [item] = listed["decisions"].as_array().unwrap().as_slice() else {
        panic!("one decision")
    };
    assert_eq!(item["project"], book.project);
    assert_eq!(item["project_name"], "Book");
    assert_eq!(item["goal"]["thread"], thread);
    assert_eq!(item["goal"]["goal"], goal["goal"]);
    assert_eq!(item["origin"], "delegate");
    assert_eq!(
        item["link"],
        json!({"thread":child,"turn":1,"target":{"kind":"request","id":request}})
    );
    assert!(!listed.to_string().contains("printf ready"));
    let wrong = book.call(json!({"op":"answer","thread":thread,"request":request,"answer":"once"}));
    assert_eq!(wrong["code"], "no-request");
    let wrong = book.call(json!({"op":"open-request","link":{"thread":thread,"turn":2,"request":request}}));
    assert!(wrong["source"].is_null());
    assert!(permission_answers(&book.harness).is_empty());
    book.assert_no_work();
    let message = book.goal_work(&thread, &goal, "ordinary", "Yes");
    assert_eq!(book.call_as(TERMINAL, &message)["reply"], "queued");
    assert_eq!(book.call(query.clone()), listed);
    assert!(permission_answers(&book.harness).is_empty());
    let refusal = json!({"op":"answer","thread":child,"request":request,"answer":"no"});
    assert_eq!(book.call_as(TERMINAL, &refusal)["reply"], "ok");
    assert_eq!(book.call_as(DRAWER, &refusal)["code"], "no-request");
    assert_eq!(permission_answers(&book.harness), [(83, Some("no".into()))]);
    assert_eq!(book.call(query)["decisions"], json!([]));
}

#[test]
fn refusing_a_command_leaves_the_other_goals_message_queued_until_its_own_turn() {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, second] = book.two_goals(&thread);
    let work = book.goal_work(&thread, &first, "working", "Check the references");
    assert_eq!(book.call_as(TERMINAL, &work)["turn"], 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.take_calls();
    book.harness.push_event(command_request(&thread, 91));
    assert!(asks_the_person(&book.svc.on_harness_readable(&mut book.log)));
    let query = json!({"op":"decisions","version":1});
    let pending = book.call_as(DRAWER, &query);
    let item = &pending["decisions"][0];
    assert_eq!(item["goal"]["goal"], first["goal"]);
    let other = book.goal_work(&thread, &second, "continue", "Compare endings");
    assert_eq!(book.call_as(TERMINAL, &other)["reply"], "queued");
    assert_eq!(book.call_as(TERMINAL, &query), pending);
    assert!(permission_answers(&book.harness).is_empty());
    let decline = json!({"op":"answer","thread":thread,"request":item["link"]["target"]["id"],"answer":"no"});
    assert_eq!(book.call(decline)["reply"], "ok");
    assert_eq!(permission_answers(&book.harness), [(91, Some("no".into()))]);
    assert_eq!(book.call(query)["decisions"], json!([]));
    book.assert_no_work();
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let calls = book.harness.calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { .. }))
    );
    let sent = calls
        .iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { turn, text, .. } => Some((*turn, text.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(sent, [(3, "Compare endings")]);
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][1]["scope"]["turn"], 3);
}

#[test]
fn goal_status_both_clients_see_one_live_request_but_only_the_surface_can_visit_it() {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, second] = book.two_goals(&thread);
    let start = book.goal_work(&thread, &second, "working", "Check references");
    let sent = book.call_as(TERMINAL, &start);
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.take_calls();
    book.harness.push_event(command_request(&thread, 82));
    let effects = book.svc.on_harness_readable(&mut book.log);
    let request = effects
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request" && b.message["state"] == "waiting")
        .unwrap()
        .message["request"]
        .clone();
    let query = book.goals(&thread);
    let page = book.call_as(TERMINAL, &query);
    assert_eq!(page, book.call_as(DRAWER, &query));
    let row = &page["status"][second["goal"].as_str().unwrap()];
    assert_eq!(row["kind"], "decision");
    assert_eq!(row["requests"], json!([{"thread":thread,"turn":2,"request":request}]));
    assert_eq!(page["status"][first["goal"].as_str().unwrap()]["kind"], "waiting");
    assert!(!page.to_string().contains("printf ready"));
    let decisions = json!({"op":"decisions","version":1});
    let listed = book.call_as(TERMINAL, &decisions);
    assert_eq!(listed, book.call_as(DRAWER, &decisions));
    assert_eq!(
        listed["decisions"],
        json!([{
            "link":{"thread":thread,"turn":2,"target":{"kind":"request","id":request}},
            "origin":"thread","reason":"command","project":book.project,"project_name":"Book",
            "goal":{"thread":thread,"goal":second["goal"],"revision":1,"text":"Read the index"}
        }])
    );
    let target = json!({"kind":"request","id":request,"share":false});
    let visit = open(&book, &thread, &second, 2, target.clone());
    assert_eq!(book.call_as(TERMINAL, &visit)["code"], "unsupported");
    let denied = book.svc.handle_thread_request(7, false, &thread, &visit, &mut book.log);
    assert_ne!(denied.reply.unwrap()["reply"], "history-source");
    for (goal, turn, share) in [(&first, 2, false), (&second, 1, false), (&second, 2, true)] {
        let mut wrong = open(&book, &thread, goal, turn, target.clone());
        wrong["link"]["target"]["share"] = json!(share);
        let reply = book.call(wrong);
        assert_eq!(reply["reply"], "history-source");
        assert!(reply["source"].is_null());
    }
    let opened = book.call(visit.clone());
    assert_eq!(opened["request"], 7);
    assert_eq!(opened["source"]["thread"], thread, "{opened}");
    assert_eq!(opened["source"]["turns"][1]["requests"][0]["request"], request);
    assert!(permission_answers(&book.harness).is_empty());
    book.assert_no_work();
    let denied = book.call(json!({"op":"answer","thread":thread,"request":request,"answer":"no"}));
    assert_eq!(denied["reply"], "ok");
    assert_eq!(permission_answers(&book.harness), [(82, Some("no".into()))]);
    assert_eq!(book.call_as(TERMINAL, &decisions)["decisions"], json!([]));
    let late = book.call(visit);
    assert_eq!(late["reply"], "history-source");
    assert!(late["source"].is_null());
    let busy = book.call(query.clone());
    assert_eq!(busy["status"][second["goal"].as_str().unwrap()]["kind"], "underway");
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let page = book.call(query.clone());
    let row = &page["status"][second["goal"].as_str().unwrap()];
    assert_eq!(row["kind"], "review");
    assert_eq!(row["result"]["excerpt"], "ok-2");
    let result = open(&book, &thread, &second, 2, json!({"kind":"result","reply":true}));
    let original = open(&book, &thread, &second, 1, json!({"kind":"source"}));
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;
    assert_eq!(book.call_as(TERMINAL, &query)["status"], page["status"]);
    assert_eq!(book.call(result.clone())["source"]["turns"][1]["answer"], "ok-2");
    assert_eq!(
        book.call(original.clone())["source"]["turns"][0]["message"],
        "Read the index"
    );
    let edit = book.change(
        &thread,
        3,
        json!({"kind":"edit","goal":second["goal"],"expected_revision":1,"text":"Check dates"}),
    );
    assert_eq!(book.call(edit)["goal"]["revision"], 2);
    assert!(book.call(result)["source"].is_null());
    assert_eq!(book.call(original)["source"]["thread"], thread);
    let mut history = query;
    history["goal"] = second["goal"].clone();
    let saved = book.call(history);
    assert!(saved.get("status").is_none());
    assert_eq!(saved["goals"][0]["state"], "open");
    assert_eq!(book.harness.spawns(), 0);
    book.assert_no_work();
}

fn forgotten_plan() -> (Book, String, Value, &'static str) {
    let (mut book, thread, _) = working_goal();
    let text = "The mill gates open at noon";
    let kept = book.call(json!({"op":"keep-note","project":book.project,"draft":{"kind":"fact","text":text}}));
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let (auth, session) = mcp_credentials(&book.harness, &thread);
    let mut request = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"find_notes","arguments":{}});
    let found = book
        .svc
        .handle_request(33, false, true, &request, &mut book.log)
        .reply
        .unwrap();
    assert_eq!(found["ok"], true, "{found}");
    let notes: Value = serde_json::from_str(found["text"].as_str().unwrap()).unwrap();
    assert_eq!(notes["notes"][0]["text"], text);
    let forgotten = book.call(json!({"op":"forget-note","project":book.project,
        "note":kept["note"]["note"],"expected_revision":1}));
    assert_eq!(forgotten["reply"], "note-forgotten", "{forgotten}");
    request["tool"] = json!("set_wait");
    (book, thread, request, text)
}

#[test]
fn goal_handoff_access_a_refused_file_wait_does_not_leave_a_watcher_behind() {
    let (mut book, _, mut request, text) = forgotten_plan();
    let idle = book.svc.wait_poll_fds().len();
    request["arguments"] = json!({"on":"file_changed","path":"proof.txt","note":text});
    let refused = book.svc.handle_request(33, false, true, &request, &mut book.log);
    let reply = refused.reply.unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["text"].as_str().unwrap().to_lowercase().contains("note"),
        "{reply}"
    );
    assert!(!refused.broadcasts.iter().any(|e| e.message["event"] == "wait"));
    let after_refusal = book.svc.wait_poll_fds().len();
    request["arguments"] = json!({"on":"file_changed","path":"proof.txt"});
    let accepted = book.svc.handle_request(33, false, true, &request, &mut book.log);
    let reply = accepted.reply.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(accepted.broadcasts.iter().any(|e| e.message["event"] == "wait"));
    assert_eq!(book.svc.wait_poll_fds().len(), idle + 1);
    assert_eq!(after_refusal, idle);
}

#[test]
fn goal_handoff_revalidation_forgetting_before_set_wait_keeps_the_plan_out_of_storage_replies_and_events() {
    let (mut book, thread, mut request, text) = forgotten_plan();
    request["arguments"] = json!({"on":"notification_arrived","note":text});
    let outcome = book.svc.handle_request(33, false, true, &request, &mut book.log);
    let reply = outcome.reply.unwrap();
    let echoed = reply["text"].as_str().unwrap().contains(text);
    let published = outcome
        .broadcasts
        .iter()
        .any(|event| event.message["event"] == "wait" && event.message["wait"]["note"] == text);
    let saved: bool = book
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM waits WHERE thread_id=?1 AND instr(spec,?2)>0)",
            [&thread, text],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((saved, echoed, published), (false, false, false));
    if reply["ok"] == true {
        let held: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        assert_eq!(held["held"], "goal-note", "{held}");
        assert!(held["note"].is_null());
    } else {
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(
            reply["text"].as_str().unwrap().to_lowercase().contains("note"),
            "{reply}"
        );
    }
}

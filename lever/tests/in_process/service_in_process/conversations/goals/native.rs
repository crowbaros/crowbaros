mod continuations;
mod origins;

use super::*;

fn working() -> (Book, String, [Value; 2]) {
    working_in(Book::with_stop_timeout(Duration::ZERO))
}

fn working_in(mut book: Book) -> (Book, String, [Value; 2]) {
    let thread = book.idle();
    let goals = book.two_goals(&thread);
    let start = book.goal_work(&thread, &goals[0], "working", "Check references");
    let sent = book.call_as(TERMINAL, &start);
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.take_calls();
    (book, thread, goals)
}

fn parent_cancellations(book: &Book) -> usize {
    task_cancellations(&book.harness)
        .iter()
        .filter(|sid| *sid == "book")
        .count()
}

fn stop(book: &mut Book, thread: &str, goal: &Value) {
    let request = book.change(
        thread,
        3,
        json!({"kind":"stop","goal":goal["goal"],"expected_revision":1}),
    );
    let reply = book.call(request);
    assert_eq!(reply["goal"]["state"], "stopped", "{reply}");
}

fn compare(book: &mut Book, thread: &str, goal: &Value) {
    finish_turn(&mut book.svc, &book.harness, &mut book.log, thread, 2);
    let other = book.goal_work(thread, goal, "continue", "Compare endings");
    let sent = book.call_as(TERMINAL, &other);
    assert_eq!(sent["turn"], 3, "{sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 3);
    book.harness.take_calls();
}

#[test]
fn goal_native_work_stop_discloses_an_unmatched_run_until_the_harness_identifies_its_call() {
    use crowbar_lever::harness::{LaunchEvent, LaunchSender, SubagentLaunch};
    for winner in [2, 3] {
        let (mut book, thread, [first, second]) = working();
        let fact = |event| HarnessEvent::Launch {
            thread_id: thread.clone(),
            event,
        };
        let sent = |call| {
            fact(LaunchEvent::Sent {
                call,
                sender: LaunchSender::Session,
            })
        };
        book.harness.push_event(sent(2));
        compare(&mut book, &thread, &second);
        book.harness.push_events([
            sent(3),
            fact(LaunchEvent::Started {
                run: 4,
                calls: vec![2, 3],
            }),
            HarnessEvent::SubagentUpdated {
                thread_id: thread.clone(),
                harness_subagent_id: "helper".into(),
                title: Some("Read".into()),
                state: Some("working".into()),
                error: None,
                launch: Some(SubagentLaunch {
                    run: Some(4),
                    ..Default::default()
                }),
            },
        ]);
        book.svc.on_harness_readable(&mut book.log);
        let status = book.call(book.goals(&thread));
        assert_eq!(status["unmatched_helpers"], 1, "{status}");
        assert!(status["goals"][0].get("scope").is_none(), "{status}");
        assert_eq!(status["goals"][1]["scope"]["background"], 0, "{status}");
        let permission = |book: &mut Book, handle| {
            let mut ask = command_request(&thread, handle);
            if let HarnessEvent::PermissionRequested {
                harness_subagent_id, ..
            } = &mut ask
            {
                *harness_subagent_id = Some("helper".into());
            }
            book.harness.push_event(ask);
            let effects = book.svc.on_harness_readable(&mut book.log);
            assert!(asks_the_person(&effects));
            effects
                .broadcasts
                .iter()
                .find(|b| b.message["state"] == "waiting")
                .unwrap()
                .message["request"]
                .clone()
        };
        let pending = permission(&mut book, 71);
        let list = book.call_as(TERMINAL, &json!({"op":"decisions","version":1}));
        let [item] = list["decisions"].as_array().unwrap().as_slice() else {
            panic!("one helper request")
        };
        assert_eq!(item["origin"], "subagent");
        assert_eq!(item["link"]["target"]["id"], pending);
        assert!(item.get("goal").is_none());
        let allow = json!({"op":"answer","thread":thread,"request":pending,"answer":"once"});
        let request = book.change(
            &thread,
            3,
            json!({"kind":"stop","goal":first["goal"],"expected_revision":1}),
        );
        let receipt = book.call(request.clone());
        assert_eq!(receipt["unmatched_helpers"], 1, "{receipt}");
        assert!(task_cancellations(&book.harness).is_empty());
        let denied = book.call(allow.clone());
        assert_eq!(denied["reply"], "error", "{denied}");
        assert!(permission_answers(&book.harness).is_empty());
        book.harness.cover_requests_in("ask-first");
        let another = permission(&mut book, 72);
        let decline = book.call(json!({"op":"answer","thread":thread,"request":another,"answer":"no"}));
        assert_eq!(decline["reply"], "ok", "{decline}");
        assert_eq!(permission_answers(&book.harness), [(72, Some("no".into()))]);
        book.harness
            .push_event(fact(LaunchEvent::Matched { run: 4, call: winner }));
        book.svc.on_harness_readable(&mut book.log);
        let cancelled = task_cancellations(&book.harness);
        assert_eq!(cancelled.contains(&"helper".to_owned()), winner == 2, "{cancelled:?}");
        let answered = book.call(allow);
        assert_eq!(answered["reply"] == "ok", winner == 3, "{answered}");
        let status = book.call(book.goals(&thread));
        assert!(status.get("unmatched_helpers").is_none(), "{status}");
        assert_eq!(
            status["goals"][1]["scope"]["background"],
            u32::from(winner == 3),
            "{status}"
        );
        let replay = book.call(request);
        assert_eq!(replay["replayed"], true, "{replay}");
        assert!(replay.get("unmatched_helpers").is_none(), "{replay}");
        assert!(task_cancellations(&book.harness).is_empty());
    }
}

#[test]
fn goal_native_work_a_late_reply_and_immediate_reuse_have_the_same_owners_at_every_batch_boundary() {
    for spoken in [false, true] {
        for stop_first in [false, true] {
            for cut in 0..=12 {
                check_reuse_in_batch(spoken, stop_first, cut);
            }
        }
    }
}

fn check_reuse_in_batch(spoken: bool, stop_first: bool, cut: usize) {
    use crowbar_lever::harness::{LaunchEvent, LaunchSender, SubagentLaunch};
    let (mut book, thread, [first, second]) = working();
    let fact = |event| HarnessEvent::Launch {
        thread_id: thread.clone(),
        event,
    };
    let sent = |call| {
        fact(LaunchEvent::Sent {
            call,
            sender: LaunchSender::Session,
        })
    };
    let work = |run| HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: "helper".into(),
        title: Some("Check".into()),
        state: Some("working".into()),
        error: None,
        launch: Some(SubagentLaunch {
            run: Some(run),
            ..Default::default()
        }),
    };
    let answer = |text: &str| HarnessEvent::SubagentMessage {
        thread_id: thread.clone(),
        harness_subagent_id: "helper".into(),
        title: None,
        role: "answer".into(),
        text: text.into(),
        begins: false,
    };
    book.harness
        .push_events([task_helper(&thread, "working"), task_helper(&thread, "done"), sent(1)]);
    compare(&mut book, &thread, &second);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let mut events = Vec::new();
    if spoken {
        events.push(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Checking names.".into(),
        });
    }
    events.extend([
        sent(2),
        fact(LaunchEvent::Started {
            run: 3,
            calls: vec![1, 2],
        }),
        work(3),
        answer("Name found."),
        task_helper(&thread, "done"),
        fact(LaunchEvent::Matched { run: 3, call: 2 }),
        HarnessEvent::LaunchedPrompt {
            thread_id: thread.clone(),
            run: 3,
            harness_subagent_id: "helper".into(),
            text: "Check names".into(),
        },
        fact(LaunchEvent::Finished {
            call: 2,
            unresolved: Vec::new(),
        }),
        fact(LaunchEvent::Started { run: 4, calls: vec![1] }),
        work(4),
        answer("Date found."),
        fact(LaunchEvent::Finished {
            call: 1,
            unresolved: Vec::new(),
        }),
    ]);
    let tail = events.split_off(cut);
    for batch in [events, tail] {
        if !batch.is_empty() {
            book.harness.push_events(batch);
            book.svc.on_harness_readable(&mut book.log);
        }
    }
    let history = book.call(json!({"op":"resume","thread":thread}));
    let turns = &history["turns"];
    let names = &turns[2 + usize::from(spoken)]["subagents"][0];
    let dates = &turns[1]["subagents"];
    assert_eq!(names["state"], "done", "cut {cut}: {history}");
    assert_eq!(names["messages"][0]["text"], "Name found.", "{history}");
    assert_eq!(names["messages"][1]["text"], "Check names", "{history}");
    assert_eq!(dates[0]["state"], "done", "{history}");
    assert_eq!(dates[1]["state"], "working", "{history}");
    assert_eq!(dates[1]["messages"][0]["text"], "Date found.", "{history}");
    assert_ne!(dates[0]["subagent"], dates[1]["subagent"]);
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][0]["scope"]["background"], 1, "{status}");
    stop(&mut book, &thread, if stop_first { &first } else { &second });
    let cancelled = task_cancellations(&book.harness);
    assert_eq!(
        cancelled.contains(&"helper".into()),
        stop_first,
        "cut {cut}: {cancelled:?}"
    );
}

#[test]
fn goal_native_work_a_change_of_launcher_in_the_same_batch_spares_the_other_branch() {
    use crowbar_lever::harness::{LaunchEvent, LaunchSender, SubagentLaunch};
    for cut in 0..=10 {
        let (mut book, thread, [first, second]) = working();
        let fact = |event| HarnessEvent::Launch {
            thread_id: thread.clone(),
            event,
        };
        let start = |run, sender| {
            [
                fact(LaunchEvent::Sent { call: run - 1, sender }),
                fact(LaunchEvent::Started {
                    run,
                    calls: vec![run - 1],
                }),
            ]
        };
        let update = |id: &str, run: Option<u64>| HarnessEvent::SubagentUpdated {
            thread_id: thread.clone(),
            harness_subagent_id: id.into(),
            title: Some(id.into()),
            state: Some(if run.is_some() { "working" } else { "done" }.into()),
            error: None,
            launch: run.map(|run| SubagentLaunch {
                run: Some(run),
                ..Default::default()
            }),
        };
        book.harness.register_subagent("reader", None);
        book.harness.push_events(start(2, LaunchSender::Session));
        book.harness
            .push_events([update("reader", Some(2)), update("reader", None)]);
        compare(&mut book, &thread, &second);
        stop(&mut book, &thread, &first);
        assert!(task_cancellations(&book.harness).is_empty());
        let mut events = Vec::from(start(4, LaunchSender::Session));
        events.push(update("check", Some(4)));
        events.extend(start(6, LaunchSender::Helper(4)));
        events.extend([update("page", Some(6)), update("check", None)]);
        events.extend(start(8, LaunchSender::Helper(2)));
        events.push(update("check", Some(8)));
        let tail = events.split_off(cut);
        let mut cancelled = Vec::new();
        book.harness.register_subagent("check", None);
        book.harness.register_subagent("page", Some("check"));
        for batch in [events, tail] {
            if batch.is_empty() {
                continue;
            }
            if batch.iter().any(|event| {
                matches!(
                    event,
                    HarnessEvent::Launch {
                        event: LaunchEvent::Started { run: 8, .. },
                        ..
                    }
                )
            }) {
                book.harness.register_subagent("check", Some("reader"));
            }
            book.harness.push_events(batch);
            book.svc.on_harness_readable(&mut book.log);
            cancelled.extend(task_cancellations(&book.harness));
        }
        assert_eq!(cancelled, ["check"], "cut {cut}");
        let saved = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(saved["turns"][2]["subagents"][1]["state"], "working", "{saved}");
    }
}

#[test]
fn goal_native_work_a_helper_waking_without_a_new_launch_keeps_its_own_stop() {
    let (mut book, thread, [first, second]) = working();
    book.harness
        .push_events([task_helper(&thread, "working"), task_helper(&thread, "done")]);
    compare(&mut book, &thread, &second);
    stop(&mut book, &thread, &first);
    assert!(task_cancellations(&book.harness).is_empty());
    let mut woke = task_helper(&thread, "working");
    if let HarnessEvent::SubagentUpdated { launch, .. } = &mut woke {
        *launch = None;
    }
    book.harness.push_event(woke);
    book.svc.on_harness_readable(&mut book.log);
    assert_eq!(task_cancellations(&book.harness), ["helper"]);
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][1]["scope"]["background"], 0, "{status}");
    assert_eq!(status["goals"][1]["scope"]["turn"], 3, "{status}");
}

#[test]
fn goal_native_work_a_waking_nested_helper_keeps_its_turn_when_the_parent_is_reused() {
    for stop_parent in [false, true] {
        let (mut book, thread, [first, second]) = working();
        book.harness.register_subagent("child", Some("helper"));
        let child = |state: &str, launch: bool| HarnessEvent::SubagentUpdated {
            thread_id: thread.clone(),
            harness_subagent_id: "child".into(),
            title: Some("Read".into()),
            state: Some(state.into()),
            error: None,
            launch: launch.then(Default::default),
        };
        book.harness.push_events([
            task_helper(&thread, "working"),
            child("working", true),
            child("done", false),
            task_helper(&thread, "done"),
        ]);
        compare(&mut book, &thread, &second);
        book.harness.push_event(task_helper(&thread, "working"));
        book.svc.on_harness_readable(&mut book.log);
        stop(&mut book, &thread, if stop_parent { &second } else { &first });
        let _ = book.harness.take_calls();
        book.harness.push_event(child("working", false));
        book.svc.on_harness_readable(&mut book.log);
        let cancelled = task_cancellations(&book.harness);
        assert_eq!(cancelled.contains(&"child".into()), !stop_parent, "{cancelled:?}");
        let saved = book.call(json!({"op":"resume","thread":thread}));
        let original = &saved["turns"][1]["subagents"];
        assert_eq!(original[1]["title"], "Read");
        assert_eq!(original[1]["parent"], original[0]["subagent"]);
        assert_eq!(saved["turns"][2]["subagents"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn goal_native_work_a_resumed_helper_works_for_the_goal_that_resumes_it() {
    for stop_first in [true, false] {
        let (mut book, thread, [first, second]) = working();
        book.harness
            .push_events([task_helper(&thread, "working"), task_helper(&thread, "done")]);
        compare(&mut book, &thread, &second);
        book.harness.push_event(task_helper(&thread, "working"));
        book.svc.on_harness_readable(&mut book.log);
        let status = book.call(book.goals(&thread));
        assert_eq!(status["goals"][1]["scope"]["background"], 1, "{status}");
        assert!(status["goals"][0].get("scope").is_none());
        let turns = book.call(json!({"op":"resume","thread":thread}))["turns"].clone();
        assert_eq!(turns[1]["subagents"][0]["state"], "done");
        assert_eq!(turns[2]["subagents"][0]["state"], "working");
        stop(&mut book, &thread, if stop_first { &first } else { &second });
        let cancelled = task_cancellations(&book.harness);
        assert_eq!(cancelled.contains(&"helper".into()), !stop_first, "{cancelled:?}");
    }
}

#[test]
fn goal_native_work_a_late_call_keeps_its_completed_run_when_the_session_is_reused() {
    let (mut book, thread, [first, second]) = working();
    let act = |call: &str, state: &str| HarnessEvent::SubagentAct {
        thread_id: thread.clone(),
        harness_subagent_id: "helper".into(),
        subagent_title: None,
        harness_call_id: call.into(),
        kind: Some("command".into()),
        title: Some(call.into()),
        state: Some(state.into()),
        detail: None,
    };
    book.harness.push_events([
        task_helper(&thread, "working"),
        act("citations", "working"),
        task_helper(&thread, "done"),
    ]);
    compare(&mut book, &thread, &second);
    let started = task_helper(&thread, "working");
    book.harness
        .push_events([started, act("ending", "working"), act("ending", "background")]);
    book.svc.on_harness_readable(&mut book.log);
    stop(&mut book, &thread, &first);
    assert!(task_cancellations(&book.harness).is_empty());
    assert!(book.harness.take_stopped_commands().is_empty());
    book.harness.push_events([
        act("citations", "background"),
        HarnessEvent::PermissionRequested {
            thread_id: thread.clone(),
            harness_subagent_id: Some("helper".into()),
            subagent_title: None,
            handle: 77,
            harness_call_id: "citations".into(),
            kind: Some("command".into()),
            title: "Check".into(),
            detail: None,
            path: None,
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        },
    ]);
    book.svc.on_harness_readable(&mut book.log);
    assert_eq!(book.harness.take_stopped_commands(), ["citations"]);
    assert!(book.harness.take_calls().iter().any(|c| matches!(
        c,
        RecordedCall::AnswerPermission {
            handle: 77,
            answer: None
        }
    )));
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][1]["scope"]["background"], 2, "{status}");
    let turns = book.call(json!({"op":"resume","thread":thread}))["turns"].clone();
    for (turn, name) in [(1, "citations"), (2, "ending")] {
        let acts = &turns[turn]["subagents"][0]["acts"];
        assert_eq!(acts.as_array().unwrap().len(), 1, "{acts}");
        assert_eq!(acts[0]["title"], name);
    }
}

#[test]
fn goal_native_work_a_helper_timeout_spares_the_other_goals_active_turn() {
    let (mut book, thread, [first, second]) = working();
    book.harness.push_event(task_helper(&thread, "working"));
    compare(&mut book, &thread, &second);
    stop(&mut book, &thread, &first);
    assert_eq!(task_cancellations(&book.harness), ["helper"]);
    book.svc.on_wake(&mut book.log);
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][1]["scope"]["turn"], 3, "{status}");
    book.harness.push_event(task_helper(&thread, "stopped"));
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][2]["state"], "done");
    assert_eq!(history["turns"][2]["answer"], "ok-3");
}

#[test]
fn goal_native_work_a_turn_timeout_waits_for_another_goals_helper() {
    let (mut book, thread, [_, second]) = working();
    book.harness.push_event(task_helper(&thread, "working"));
    compare(&mut book, &thread, &second);
    stop(&mut book, &thread, &second);
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    book.svc.on_wake(&mut book.log);
    assert!(!book.harness.take_calls().contains(&RecordedCall::KilledTree));
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][0]["scope"]["background"], 1, "{status}");
    book.harness.push_event(task_helper(&thread, "done"));
    book.svc.on_harness_readable(&mut book.log);
    book.svc.on_wake(&mut book.log);
    assert!(book.harness.take_calls().contains(&RecordedCall::KilledTree));
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][1]["subagents"][0]["state"], "done");
    assert_eq!(history["turns"][2]["state"], "stopped");
}

#[test]
fn goal_native_work_a_session_job_survives_the_timeout_until_a_thread_stop() {
    let (mut book, thread, [first, _]) = working();
    let job = json!({"wait":"w-scheduled","thread":thread,"on":"session","what":"Claude Code job"});
    book.harness
        .set_session_wait(Some(serde_json::from_value(job).unwrap()));
    stop(&mut book, &thread, &first);
    book.svc.on_wake(&mut book.log);
    assert!(!book.harness.take_calls().contains(&RecordedCall::KilledTree));
    let waits = json!({"op":"waits","thread":thread});
    assert_eq!(book.call(waits.clone())["waits"][0]["wait"], "w-scheduled");
    assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
    assert_eq!(book.call(waits)["waits"], json!([]));
}

#[test]
fn goal_native_work_includes_a_background_command_after_its_helper_finishes() {
    let (mut book, thread, [first, _]) = working();
    let act = |state: &str| HarnessEvent::SubagentAct {
        thread_id: thread.clone(),
        harness_subagent_id: "helper".into(),
        subagent_title: Some("Check".into()),
        harness_call_id: "check".into(),
        kind: Some("command".into()),
        title: Some("Check the index".into()),
        state: Some(state.into()),
        detail: None,
    };
    book.harness.push_events([
        task_helper(&thread, "working"),
        act("working"),
        act("background"),
        task_helper(&thread, "done"),
    ]);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][0]["scope"]["background"], 1, "{status}");
    assert!(status["goals"][1].get("scope").is_none());
    stop(&mut book, &thread, &first);
    assert_eq!(book.harness.take_stopped_commands(), ["check"]);
    assert!(task_cancellations(&book.harness).is_empty());
}

fn command(thread: &str, state: &str) -> HarnessEvent {
    HarnessEvent::Act {
        thread_id: thread.into(),
        harness_call_id: "check".into(),
        is_new: state == "working",
        kind: Some("command".into()),
        title: Some("Check the index".into()),
        state: Some(state.into()),
        detail: None,
    }
}

#[test]
fn goal_native_work_stops_a_command_first_reported_in_the_background_after_done() {
    let (mut book, thread, [first, _]) = working();
    book.harness.push_event(command(&thread, "working"));
    book.svc.on_harness_readable(&mut book.log);
    stop(&mut book, &thread, &first);
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.push_event(command(&thread, "background"));
    book.svc.on_harness_readable(&mut book.log);
    assert_eq!(book.harness.take_stopped_commands(), ["check"]);
}

#[test]
fn goal_native_work_a_late_background_update_keeps_its_original_turn_while_another_goal_works() {
    let (mut book, thread, [first, second]) = working();
    book.harness.push_event(command(&thread, "working"));
    compare(&mut book, &thread, &second);
    stop(&mut book, &thread, &first);
    book.harness
        .push_events([command(&thread, "background"), command(&thread, "background")]);
    book.svc.on_harness_readable(&mut book.log);
    assert_eq!(book.harness.take_stopped_commands(), ["check"]);
    assert!(task_cancellations(&book.harness).is_empty());
    book.svc.on_wake(&mut book.log);
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][1]["scope"]["turn"], 3, "{status}");
    assert_eq!(status["goals"][1]["scope"]["background"], 0);
    book.harness.push_event(command(&thread, "stopped"));
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][1]["acts"][0]["state"], "stopped");
    assert_eq!(history["turns"][2]["answer"], "ok-3");
}

#[test]
fn project_capacity_a_delayed_stop_never_deletes_a_new_question_from_an_older_helper() {
    use crate::common::fake_root_helper::{Answer, FakeRootHelper};
    use std::sync::mpsc;
    let (mut book, thread, [first, second]) = working();
    book.harness.register_subagent("helper", None);
    book.harness.push_event(task_helper(&thread, "working"));
    compare(&mut book, &thread, &second);
    let (_a, one) = mpsc::channel();
    let (_b, two) = mpsc::channel();
    let mut holds = [one, two].into_iter();
    let root = FakeRootHelper::spawn(&book.dir.0.join("decision.sock"), move |_| {
        Answer::Hold(holds.next().unwrap())
    });
    book.svc.set_root_helper_socket(root.path.clone());
    let (auth, session) = mcp_credentials(&book.harness, &thread);
    let mut call =
        json!({"op":"mcp-call","tool":"run_as_root","auth":auth,"session":session,"arguments":{"argv":["true"]}});
    let asked = book.svc.handle_request(81, false, true, &call, &mut book.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    root.wait_for_requests(1);
    book.db
        .execute_batch(
            "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let stopped = book.call_as(TERMINAL, &json!({"op":"stop","thread":thread,"turn":3}));
    assert_eq!(stopped["code"], "storage-error", "{stopped}");
    root.wait_for_withdrawn(1);
    call["meta_session"] = json!("helper");
    let asked = book.svc.handle_request(82, false, true, &call, &mut book.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    root.wait_for_requests(2);
    let query = book.goals(&thread);
    let key = first["goal"].as_str().unwrap();
    let before = book.call(query.clone());
    let pending = &before["status"][key]["desktop_asks"];
    assert_eq!(pending.as_array().map(Vec::len), Some(1), "{before}");
    let turns = |book: &Book| {
        book.db
            .prepare("SELECT turn_number FROM root_asks ORDER BY turn_number")
            .unwrap()
            .query_map([], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(turns(&book), [2, 3]);
    let still_pending = book.svc.on_wake(&mut book.log);
    assert!(
        still_pending
            .broadcasts
            .iter()
            .all(|event| event.message["event"] != "goals-changed")
    );
    let retry = book.call(query.clone());
    assert_eq!(&retry["status"][key]["desktop_asks"], pending, "{retry}");
    book.db.execute_batch("DROP TRIGGER deny_retirement").unwrap();
    book.svc.on_wake(&mut book.log);
    assert_eq!(turns(&book), [2]);
    let after = book.call(query);
    assert_eq!(&after["status"][key]["desktop_asks"], pending, "{after}");
    let decisions = book.call_as(TERMINAL, &json!({"op":"decisions","version":1}));
    assert_eq!(decisions["decisions"].as_array().map(Vec::len), Some(1), "{decisions}");
    assert_eq!(decisions["decisions"][0]["goal"]["goal"], first["goal"]);
}

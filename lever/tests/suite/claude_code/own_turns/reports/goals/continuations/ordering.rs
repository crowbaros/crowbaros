use super::*;

enum StoppedRun {
    Goal,
    Thread,
    Report,
}

#[test]
fn goal_shutdown_a_late_helper_stays_with_its_stopped_turn_during_a_new_message() {
    for run in [StoppedRun::Goal, StoppedRun::Thread, StoppedRun::Report] {
        late_registration(run, true);
    }
}

#[test]
fn goal_shutdown_a_late_command_stays_with_its_stopped_turn_during_a_new_message() {
    for run in [StoppedRun::Goal, StoppedRun::Thread, StoppedRun::Report] {
        late_registration(run, false);
    }
}

#[test]
fn goal_shutdown_a_resumed_helpers_new_command_has_its_own_goal() {
    resumed_commands(false);
}

#[test]
fn goal_shutdown_a_completed_helpers_late_command_remains_stopped() {
    resumed_commands(true);
}

fn resumed_commands(completed: bool) {
    let dir = TempDir::new();
    let helper = |call: &str| {
        json!({"step":"session_event","message":{
            "type":"system","subtype":"task_started","task_id":"helper","tool_use_id":call,
            "task_type":"local_agent","is_backgrounded":true,"description":"Review the ending"
        }})
    };
    let launch = |parent: &str, call: &str| {
        json!({"step":"session_event","message":{
            "type":"assistant","parent_tool_use_id":parent,"message":{"role":"assistant","content":[{
                "type":"tool_use","id":call,"name":"Bash","input":{"command":"cat draft.txt","run_in_background":true}
            }]}
        }})
    };
    let register = |call: &str| {
        json!({"step":"session_event","message":{
            "type":"system","subtype":"task_started","task_id":format!("task-{call}"),"tool_use_id":call,
            "task_type":"local_bash","is_backgrounded":true,"owned_by_subagent":true,"parent_task_id":"helper"
        }})
    };
    let mut next = json!([helper("first"),launch("first","old"),{"step":"text","text":"Starting."},{"step":"sleep_ms","ms":30000}]);
    let mut options = json!({"rules":[{"contains":"Check dates","steps":[
        helper("second"),launch("second","fresh"),register("old"),register("fresh"),
        {"step":"text","text":"Checking."}
    ]}]});
    let end = json!({"step":"session_event","message":{"type":"system","subtype":"task_notification",
        "task_id":"helper","tool_use_id":"first","status":if completed {"completed"} else {"stopped"}}});
    if completed {
        next.as_array_mut().unwrap().insert(2, end);
    } else {
        options["rules"][0]["steps"].as_array_mut().unwrap().insert(0, end);
    }
    let mut book = Conversation::prepared(&dir.0, next, command("draft", json!([])), &[], options);
    book.send(1, "Compare endings");
    read_until(&mut book.peer, |event| event["event"] == "text" && event["turn"] == 2);
    let reply = call(&mut book.person, json!({"op":"stop","thread":book.thread}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(
        turn_events(&mut book.peer, &book.thread, 2).last().unwrap()["event"],
        "stopped"
    );
    let mut expected = Vec::new();
    if !completed {
        logged(&dir.0, "stop_task");
        expected.push("helper");
    }
    assert_eq!(stop_requests(&dir.0), expected);
    book.send(0, "Check dates");
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 3)), "Checking.");
    expected.push("task-old");
    common::wait_within(std::time::Duration::from_secs(3), "the old command to stop", || {
        stop_requests(&dir.0).len() >= expected.len()
    });
    assert_eq!(stop_requests(&dir.0), expected);
    let history = call(&mut book.person, json!({"op":"resume","thread":book.thread}));
    let old = &history["turns"][1]["subagents"][0];
    let fresh = &history["turns"][2]["subagents"][0];
    assert_ne!(old["subagent"], fresh["subagent"]);
    assert_eq!(old["state"], if completed { "done" } else { "stopped" }, "{old}");
    assert_eq!(fresh["state"], "working", "{fresh}");
    for helper in [old, fresh] {
        assert_eq!(helper["acts"].as_array().unwrap().len(), 1, "{helper}");
    }
    let page = book.page();
    assert_eq!(page["goals"][0]["scope"]["background"], 2, "{page}");
    assert_eq!(page["goals"][1]["scope"]["background"], 1, "{page}");
    book.change(1, "stop", 1);
    assert_eq!(book.page()["goals"][0]["scope"]["background"], 2);
    book.change(0, "stop", 1);
    expected.extend(["helper", "task-fresh"]);
    common::wait_within(std::time::Duration::from_secs(3), "the resumed work to stop", || {
        stop_requests(&dir.0).len() >= expected.len()
    });
    assert_eq!(stop_requests(&dir.0), expected);
}

fn late_registration(run: StoppedRun, agent: bool) {
    let whole_thread = !matches!(run, StoppedRun::Goal);
    let dir = TempDir::new();
    let (name, input, kind) = if agent {
        (
            "Agent",
            json!({"prompt":"Review the ending","subagent_type":"general-purpose","run_in_background":true}),
            "local_agent",
        )
    } else {
        (
            "Bash",
            json!({"command":"cat draft.txt","run_in_background":true}),
            "local_bash",
        )
    };
    let launch = json!({"step":"session_event","message":{
        "type":"assistant","parent_tool_use_id":null,"message":{"role":"assistant","content":[{
            "type":"tool_use","id":"start-review","name":name, "input":input
        }]}
    }});
    let mut started = json!({"step":"session_event","message":{
        "type":"system","subtype":"task_started","task_id":"review","tool_use_id":"start-review",
        "run_id":"run-review","task_type":kind,"is_backgrounded":true,"description":"Review the ending"
    }});
    if agent {
        started["message"]["spawn_depth"] = json!(1);
        started["message"]["subagent_type"] = json!("general-purpose");
    }
    let next = json!([launch,{"step":"text","text":"Starting."},{"step":"sleep_ms","ms":30000}]);
    let options = json!({"rules":[{"contains":"Check dates","steps":[started,{"step":"text","text":"Checking."}]}]});
    let mut book = if matches!(run, StoppedRun::Report) {
        let mut book = Conversation::scripted(&dir.0, json!([]), command("draft", next), &[], options);
        release(&dir.0, "ready");
        assert_eq!(own_turn(&mut book.peer), 3);
        book
    } else {
        let draft = command("draft", json!([]));
        let mut book = if whole_thread {
            let mut book = Conversation::prepared(&dir.0, next, draft, &[], options);
            book.send(0, "Plan the index");
            assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 2)), "Ready.");
            book
        } else {
            Conversation::scripted(&dir.0, next, draft, &[], options)
        };
        book.send(1, "Compare endings");
        book
    };
    read_until(&mut book.peer, |event| event["event"] == "text" && event["turn"] == 3);
    if whole_thread {
        let reply = call(&mut book.person, json!({"op":"stop","thread":book.thread}));
        assert_eq!(reply["reply"], "ok", "{reply}");
    } else {
        book.change(1, "stop", 1);
    }
    assert_eq!(
        turn_events(&mut book.peer, &book.thread, 3).last().unwrap()["event"],
        "stopped"
    );
    let prompt = json!({"op":"send","thread":book.thread,"conversation":book.project,
        "draft_key":"dates","workspace":{"type":"root","folder":book.folder},
        "expected_mode":"ask-first","text":"Check dates","goal":{"goal":book.goals[0],"expected_revision":1}});
    let reply = call(&mut book.peer, prompt);
    assert_eq!(reply["turn"], 4, "{reply}");
    if agent {
        let registered = read_until(&mut book.peer, |event| event["event"] == "subagent");
        assert_eq!(registered["turn"], 3, "{registered}");
    }
    let result = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(text_of(&result), "Checking.");
    logged(&dir.0, "stop_task");
    assert_eq!(stop_requests(&dir.0), ["review"]);
    let history = call(&mut book.person, json!({"op":"resume","thread":book.thread}));
    if agent {
        assert_eq!(
            history["turns"][2]["subagents"][0]["title"], "Review the ending",
            "{history}"
        );
        assert!(history["turns"][3]["subagents"].as_array().is_none_or(Vec::is_empty));
    } else {
        assert!(
            history["turns"][2]["acts"]
                .as_array()
                .is_some_and(|acts| !acts.is_empty()),
            "{history}"
        );
        assert!(history["turns"][3]["acts"].as_array().is_none_or(Vec::is_empty));
    }
    if !whole_thread {
        assert_eq!(book.page()["goals"][0]["scope"]["background"], 1);
    }
}

#[test]
fn goal_registration_a_queued_prompt_returned_after_the_report_ends_is_withdrawn_on_goal_stop() {
    let dir = TempDir::new();
    let mut book = overlapping(
        &dir.0,
        command("draft", json!([{"step":"text","text":"Reviewed."}])),
        json!([{"step":"text","text":"Compared."}]),
        json!({"keep_queued_on_interrupt":true}),
    );
    release(&dir.0, "submit");
    assert_eq!(own_turn(&mut book.peer), 4);
    let report = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(text_of(&report), "Reviewed.");
    book.change(1, "stop", 1);
    logged(&dir.0, "cancel_async_message");
    let log = live_log_entries(&dir.0.join("log"));
    let waiting = log.iter().find(|event| event["event"] == "steer_queued").unwrap();
    let cancelled = log
        .iter()
        .find(|event| event["event"] == "cancel_async_message")
        .unwrap();
    assert_eq!(cancelled["message_uuid"], waiting["uuid"]);
    assert_eq!(cancelled["cancelled"], true);
    let ended = turn_events(&mut book.peer, &book.thread, 3);
    assert_eq!(ended.last().unwrap()["event"], "stopped", "{ended:?}");
    assert_eq!(text_of(&ended), "");
    let history = call(&mut book.person, json!({"op":"resume","thread":book.thread}));
    assert_eq!(history["turns"][3]["state"], "done");
    assert_eq!(history["turns"][3]["answer"], "Reviewed.");
}

pub(super) fn logged(dir: &Path, name: &str) {
    common::wait_within(std::time::Duration::from_secs(5), name, || {
        live_log_entries(&dir.join("log"))
            .iter()
            .any(|event| event["event"] == name)
    });
}

#[test]
fn goal_ordering_claude_keeps_a_submitted_report_when_the_next_prompt_is_withdrawn() {
    let dir = TempDir::new();
    let mut draft = command("draft", json!([targets("late"),{"step":"text","text":"Reviewed."}]));
    draft["before_init"] = json!(dir.0.join("init"));
    let mut book = overlapping(&dir.0, draft, json!([{"step":"text","text":"Compared."}]), json!({}));
    release(&dir.0, "submit");
    logged(&dir.0, "report_submitted");
    book.change(1, "stop", 1);
    assert_eq!(
        turn_events(&mut book.peer, &book.thread, 3).last().unwrap()["event"],
        "stopped"
    );
    logged(&dir.0, "cancel_async_message");
    release(&dir.0, "init");
    assert_eq!(own_turn(&mut book.peer), 4);
    let report = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(report.last().unwrap()["event"], "done", "{report:?}");
    assert_eq!(text_of(&report), "Reviewed.");
    assert_eq!(json!(calls(&dir.0)), json!([["late", false]]));
    assert!(
        !live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|event| event["event"] == "interrupt")
    );
}

#[test]
fn goal_ordering_claude_keeps_the_stopped_owner_when_a_command_registers_late() {
    let dir = TempDir::new();
    let mut next = command(
        "other",
        json!([{"step":"sleep_ms","ms":500},{"step":"text","text":"Old work."}]),
    );
    next["register_after_interrupt"] = json!(true);
    next["until"] = json!(dir.0.join("other"));
    let mut book = Conversation::start(&dir.0, json!([next]), json!([{"step":"text","text":"Reviewed."}]));
    book.send(1, "Compare endings");
    logged(&dir.0, "launching");
    book.change(1, "stop", 1);
    let ended = turn_events(&mut book.peer, &book.thread, 3);
    assert_eq!(ended.last().unwrap()["event"], "stopped", "{ended:?}");
    logged(&dir.0, "stop_task");
    assert_eq!(stop_requests(&dir.0), ["other"]);
    release(&dir.0, "ready");
    assert_eq!(own_turn(&mut book.peer), 4);
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 4)), "Reviewed.");
    release(&dir.0, "other");
    late(&mut book, 5);
}

#[test]
fn goal_ordering_claude_a_second_idle_notification_gets_its_own_quiet_window() {
    let dir = TempDir::new();
    let mut draft = command("draft", json!([]));
    draft["notification_only"] = json!(true);
    let mut other = command("other", json!([{"step":"text","text":"Compared."}]));
    other["after_ms"] = json!(1250);
    other["before_submit"] = json!(dir.0.join("submit"));
    let mut book = Conversation::configured(
        &dir.0,
        json!([other,started("other"),{"step":"text","text":"Comparing."}]),
        draft,
        &["--wake-quiet-ms".into(), "1000".into()],
    );
    book.send(1, "Compare endings");
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 3)), "Comparing.");
    assert_eq!(book.page()["goals"][1]["scope"]["background"], 1);
    announced(&mut book, &dir.0, "ready");
    common::wait_until("second command to finish", || {
        book.page()["goals"][1].get("scope").is_none()
    });
    let saved = call(
        &mut book.peer,
        json!({"op":"send","thread":book.thread,"text":"Read the introduction"}),
    );
    assert_eq!(saved["reply"], "queued", "{saved}");
    release(&dir.0, "submit");
    assert_eq!(own_turn(&mut book.peer), 4);
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 4)), "Compared.");
    assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 5)), "Ready.");
}

#[test]
fn goal_ordering_claude_whole_thread_stop_withdraws_a_prompt_returned_as_still_queued() {
    let dir = TempDir::new();
    let draft = command(
        "draft",
        json!([{"step":"text","text":"Reviewing."},{"step":"sleep_ms","ms":30000}]),
    );
    let mut book = overlapping(
        &dir.0,
        draft,
        json!([{"step":"text","text":"Compared."}]),
        json!({"keep_queued_on_interrupt":true}),
    );
    release(&dir.0, "submit");
    read_until(&mut book.peer, |event| event["event"] == "text" && event["turn"] == 4);
    let reply = call(&mut book.person, json!({"op":"stop","thread":book.thread}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    logged(&dir.0, "cancel_async_message");
    common::wait_until("both turns to stop", || {
        let history = call(&mut book.person, json!({"op":"resume","thread":book.thread}));
        history["turns"][2]["state"] == "stopped" && history["turns"][3]["state"] == "stopped"
    });
    let log = live_log_entries(&dir.0.join("log"));
    let waiting = log.iter().find(|event| event["event"] == "steer_queued").unwrap();
    let cancels: Vec<_> = log
        .iter()
        .filter(|event| event["event"] == "cancel_async_message")
        .collect();
    assert_eq!(cancels.len(), 1, "{log:?}");
    assert_eq!(cancels[0]["message_uuid"], waiting["uuid"]);
    assert_eq!(cancels[0]["cancelled"], true);
    assert_eq!(
        log.iter().filter(|event| event["event"] == "interrupt").count(),
        1,
        "{log:?}"
    );
}

#[test]
fn goal_ordering_claude_a_report_taking_the_prompt_mid_command_cannot_use_its_access() {
    let dir = TempDir::new();
    let mut book = delayed(
        &dir.0,
        json!([
            {"step":"command","id":"review","movable":false,"until":dir.0.join("finish")},
            targets("late"), {"step":"text","text":"Reviewed."}
        ]),
    );
    release(&dir.0, "submit");
    assert_eq!(own_turn(&mut book.peer), 4);
    release(&dir.0, "finish");
    let report = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(report.last().unwrap()["event"], "done", "{report:?}");
    let prompt = turn_events(&mut book.peer, &book.thread, 3);
    assert_eq!(prompt.last().unwrap()["event"], "done", "{prompt:?}");
    assert_eq!(json!(calls(&dir.0)), json!([["late", false]]));
    let chosen = book.goals[1].as_str().unwrap();
    let response = text_of(&prompt);
    let (instructions, answer) = response.split_once("\n\n").unwrap();
    assert!(instructions.starts_with(&format!("Read: The person chose project goal {chosen} at revision 1 ")));
    assert!(!instructions.contains(book.goals[0].as_str().unwrap()));
    assert_eq!(answer, "Compare endings \n\nReviewed.");
}

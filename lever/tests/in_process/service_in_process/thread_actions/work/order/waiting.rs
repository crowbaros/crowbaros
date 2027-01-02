mod goal_returns;

use super::*;
use crowbar_lever::keyring::MemoryKeyring;
use crowbar_lever::settings::{SETTINGS_VERSION, SettingsManager};
use crowbar_protocol::lever::InstanceState;

const NAMES: [&str; 3] = ["“Check the API”", "“Check the tests”", "“Write the summary”"];

fn chain() -> Plan {
    let steps = [step("opencode", "Check the API", &[]), step("claude", "Write it", &[1])];
    Plan::new(FULL, "each", &steps)
}

#[test]
fn a_start_waits_for_what_passes_by_itself() {
    for what in [
        "comparison",
        "parent session",
        "parent mode",
        "parent turn",
        "parent move",
        "move of a closed parent",
        "mode on its way to the parent",
        "Model on its way to the parent",
        "Models",
    ] {
        let mut plan = chain();
        plan.open(0);
        let parent = plan.working.parent.clone();
        match what {
            "comparison" => plan.working.pair.service.hold_comparisons_for_test(true),
            "parent session" => change_instance(&mut plan, "fake", |instance| instance["args"] = json!(["again"])),
            "parent mode" => plan.working.pair.harness.set_session_mode("main", "ask-first"),
            "parent turn" => {
                plan.end_parent(1);
                offer_high(&plan.working.pair, "main");
                let sent = json!({"op":"send","thread":parent,"text":"Think harder.","effort":"high"});
                assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
            }
            "parent move" | "move of a closed parent" => {
                plan.end_parent(1);
                if what != "parent move" {
                    plan.working.pair.harness.mark_exited(&parent);
                    plan.rest();
                }
                let choose = json!({"op":"set-model","thread":parent,"instance":"antigravity","model":"gemini-4-neon"});
                let reply = person(&mut plan.working.pair, &choose);
                assert_eq!(reply["reply"], "model-set", "{reply}");
            }
            "mode on its way to the parent" => {
                plan.end_parent(1);
                let choose = json!({"op":"set-mode","thread":parent,"mode":"ask-first"});
                let pair = &mut plan.working.pair;
                assert!(
                    pair.service
                        .handle_request(PERSON, false, false, &choose, &mut pair.log)
                        .reply
                        .is_none()
                );
            }
            "Model on its way to the parent" => {
                plan.end_parent(1);
                let choose = json!({"op":"set-model","thread":parent,"model":MODEL});
                let pair = &mut plan.working.pair;
                assert!(
                    pair.service
                        .handle_request(PERSON, false, false, &choose, &mut pair.log)
                        .reply
                        .is_none()
                );
            }
            _ => refresh(&mut plan.working.pair, "claude"),
        }
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.waits(1);
        let needs = what.contains("move").then_some(json!("move"));
        assert_eq!(plan.row(1).get("needs"), needs.as_ref(), "{what}");
        match what {
            "comparison" => plan.working.pair.service.hold_comparisons_for_test(false),
            "parent session" => plan.end_parent(1),
            "parent mode" => plan.working.pair.harness.set_session_mode("main", FULL),
            "parent turn" => assert!(plan.working.prompt_in(&parent, 2).is_some()),
            "parent move" | "move of a closed parent" => {
                let choose = json!({"op":"set-model","thread":parent,"instance":"fake","model":MODEL});
                let reply = person(&mut plan.working.pair, &choose);
                assert_eq!(reply["reply"], "model-set", "{reply}");
            }
            "mode on its way to the parent" => plan.working.pair.selected(HarnessEvent::ModeSetFailed {
                thread_id: parent,
                turn: None,
                message: "Not now.".into(),
            }),
            "Model on its way to the parent" => plan.working.pair.selected(HarnessEvent::ModelSetFailed {
                thread_id: parent,
                turn: None,
                message: "Not now.".into(),
            }),
            _ => answer_models(&mut plan.working.pair, "sonnet"),
        }
        plan.started(1);
    }
}

#[derive(Clone, Copy, Debug)]
enum Answer {
    Offered,
    EffortsLater,
    Gone,
    Fails,
}

#[test]
fn a_start_waits_for_the_free_models_a_harness_had_and_then_reads_what_it_offers_now() {
    for answer in [Answer::Offered, Answer::EffortsLater, Answer::Gone, Answer::Fails] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        refresh(&mut working.pair, "opencode");
        answer_models_asked(&mut working.pair, "house/large");
        working.pair.harness.take_calls();
        let paid = with("opencode", &json!({"model":"house/large"}));
        let mut last = paid.clone();
        last["after"] = json!([1]);
        let mut plan = Plan::on(working, "each", &[paid.clone(), last]);
        plan.working.pair.service.set_start_again_after(Duration::ZERO);
        plan.open(0);
        let beside = plan.give(&json!({"key":"beside","assignments":[paid]}));
        let beside = beside["tasks"][0]["child"].as_str().unwrap().to_owned();
        open_on(&mut plan.working, &beside, "beside", FULL, "house/large");
        assert!(plan.working.prompt_in(&beside, 1).is_some());
        let off = json!({"op":"set-free-models","instance":"opencode","enabled":false});
        assert_eq!(by_person(&mut plan.working.pair, &off)["reply"], "free-models");
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.working.pair.harness.take_calls();
        plan.waits(1);
        let read = |call: &RecordedCall| matches!(call, RecordedCall::ProbeModels { .. });
        assert!(!plan.working.pair.harness.calls().iter().any(read), "{answer:?}");
        plan.working.end(&beside, 1);
        match answer {
            Answer::Offered => answer_models(&mut plan.working.pair, "house/large"),
            Answer::Gone => answer_models(&mut plan.working.pair, "house/small"),
            Answer::EffortsLater => {
                let pair = &mut plan.working.pair;
                pair.wait_for(|call| matches!(call, RecordedCall::Spawn { .. }));
                pair.selected(HarnessEvent::Initialized);
                let RecordedCall::ProbeModels { cwd } = pair.wait_for(read) else {
                    unreachable!()
                };
                let mut offered = one_model_catalog("house/large");
                offered.efforts.clear();
                pair.selected(HarnessEvent::ModelsProbed {
                    cwd,
                    result: Ok(offered),
                });
                let RecordedCall::ProbeEfforts { cwd, model } =
                    pair.wait_for(|call| matches!(call, RecordedCall::ProbeEfforts { .. }))
                else {
                    unreachable!()
                };
                assert_eq!(model, "house/large");
                pair.selected(HarnessEvent::EffortsProbed {
                    target: EffortTarget::new(cwd, model),
                    result: Ok(vec![EffortOption {
                        id: "high".into(),
                        name: "High".into(),
                    }]),
                });
            }
            Answer::Fails => {
                let pair = &mut plan.working.pair;
                pair.wait_for(|call| matches!(call, RecordedCall::Spawn { .. }));
                pair.selected(HarnessEvent::Initialized);
                for _ in 0..3 {
                    let RecordedCall::ProbeModels { cwd } = pair.wait_for(read) else {
                        unreachable!()
                    };
                    pair.selected(HarnessEvent::ModelsProbed {
                        cwd,
                        result: Err("It broke.".into()),
                    });
                }
            }
        }
        match answer {
            Answer::Offered | Answer::EffortsLater => {
                let child = plan.started(1);
                let sql = "SELECT model FROM threads WHERE id=?1";
                assert_eq!(plan.working.text(sql, &child), "house/large");
            }
            Answer::Gone => plan.never_starts(
                1,
                "This harness does not offer the requested Model in the parent’s folder.",
            ),
            Answer::Fails => plan.never_starts(
                1,
                "opencode can’t take this work: Models for this folder have not been checked.",
            ),
        }
    }
}

#[test]
fn lever_rests_between_tries_when_neither_a_start_nor_an_ending_can_be_saved() {
    let mut plan = chain();
    plan.open(0);
    let full = "CREATE TRIGGER full BEFORE UPDATE OF state ON tasks
         WHEN OLD.state='starting' BEGIN SELECT RAISE(ABORT,'full'); END";
    plan.working.pair.db.execute_batch(full).unwrap();
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    plan.waits(1);
    let steps = [step("opencode", "Check the tests", &[]), step("claude", "Sum up", &[1])];
    let mut other = request("each", &steps);
    other["key"] = json!("other");
    let given = plan.give(&other);
    let second = plan.ids.len();
    let tasks = given["tasks"].as_array().unwrap().iter();
    plan.ids
        .extend(tasks.map(|task| task["task"].as_str().unwrap().to_owned()));
    plan.fail(second);
    std::thread::sleep(Duration::from_millis(300));
    plan.wake();
    let wait = plan.working.pair.service.poll_timeout_ms();
    assert!(wait > 0, "{wait}");
    plan.working.pair.db.execute_batch("DROP TRIGGER full").unwrap();
    plan.started(1);
    plan.never_starts(second + 1, "This task waited for “Check the tests”, which failed.");
}

#[test]
fn a_failed_task_ends_what_comes_after_it_and_leaves_the_rest_to_report() {
    let mut plan = Plan::new(FULL, "group", &three([&[], &[], &[1]]));
    plan.fail(0);
    plan.never_starts(2, &format!("This task waited for {}, which failed.", NAMES[0]));
    let notice = plan.takes_notice();
    assert!(notice.contains("\"outcome\":\"didn’t start\""), "{notice}");
    assert!(notice.contains("1 other task is still running."), "{notice}");
    let row = plan.row(2);
    assert!(row.get("return_pending").is_none(), "{row}");
    plan.finish(1, "Nine tests pass.");
    plan.end_parent(1);
    let (text, evidence) = plan.report(2);
    let states: Vec<_> = evidence.iter().map(|task| task["state"].as_str().unwrap()).collect();
    assert_eq!(states, ["failed", "done", "failed"], "{text}");
    assert_eq!(evidence[2]["prompt_sent"], false, "{text}");
    assert_eq!(evidence[2]["after"][0]["state"], "failed", "{text}");
}

#[test]
fn work_that_never_began_names_the_access_it_was_approved_for_and_refused_work_names_no_mode() {
    for (work, access, mode) in [
        (assign("opencode"), "parent", FULL),
        (asks("claude", "files-only"), "files-only", "read-only+never"),
    ] {
        let mut last = work;
        last["after"] = json!([1]);
        let nowhere = with("fake", &json!({"model":"nowhere"}));
        for (end, state) in [("fail", "failed"), ("cancel", "stopped")] {
            let mut plan = Plan::new(FULL, "each", &[assign("fake"), last.clone(), nowhere.clone()]);
            let never_began = |plan: &mut Plan, state: &str| {
                let row = plan.row(1);
                assert_eq!(
                    (&row["state"], &row["access"], &row["mode"]),
                    (&json!(state), &json!(access), &json!(mode)),
                    "{row}"
                );
                assert!(row.get("child").is_none() && row["after"].is_array(), "{row}");
            };
            never_began(&mut plan, "starting");
            if end == "fail" {
                plan.fail(0);
            } else {
                let task = json!({"task":plan.ids[1]});
                assert_eq!(plan.call("cancel_task", task)["ok"], true);
            }
            ends_from(&mut plan, 1, state);
            never_began(&mut plan, state);
            let refused = plan.row(2);
            assert_eq!(refused["state"], "refused", "{refused}");
            for field in ["mode", "child", "after"] {
                assert!(refused.get(field).is_none(), "{field}: {refused}");
            }
        }
    }
}

pub(super) fn ends_from(plan: &mut Plan, index: usize, state: &str) -> Value {
    plan.until("a task ends", |plan| plan.row(index).get("ended").is_some());
    plan.rest();
    let row = plan.row(index);
    assert_eq!(row["state"], state, "{row}");
    assert_eq!(plan.child(index), None);
    row
}

pub(super) fn until_checked(plan: &mut Plan) {
    let ended = plan.child(0).unwrap();
    let checking = |plan: &Plan| plan.working.pair.service.next_project_check_for_test().is_some();
    plan.until("the comparison and the checks after it end", |plan| {
        !plan.working.comparing(&ended, 1) && !checking(plan)
    });
    plan.working.pair.harness.set_session_mode("main", FULL);
    plan.until("a folder check", |plan| checking(plan));
    assert_eq!(plan.child(1), None);
}

#[test]
fn a_stop_ends_a_waiting_task_even_while_its_folder_is_checked() {
    let stops = ["thread", "turn", "group", "everything", "archive", "the parent's group"];
    for (stop, due) in stops.map(|stop| (stop, true)).into_iter().chain([("thread", false)]) {
        let mut plan = chain();
        plan.open(0);
        if due {
            plan.working.pair.harness.set_session_mode("main", "ask-first");
            plan.ends(0, "Twelve calls.", TurnOutcome::Done);
            plan.waits(1);
            until_checked(&mut plan);
        }
        let parent = plan.working.parent.clone();
        let group = plan.row(1)["group"].clone();
        if stop == "the parent's group" {
            assert_eq!(plan.call("cancel_task", json!({"group":group}))["ok"], true);
        } else {
            let request = match stop {
                "thread" => json!({"op":"stop","thread":parent}),
                "turn" => json!({"op":"stop","thread":parent,"turn":1}),
                "group" => json!({"op":"stop-group","thread":parent,"group":group}),
                "everything" => json!({"op":"stop-all"}),
                _ => json!({"op":"archive","thread":parent}),
            };
            let reply = by_person(&mut plan.working.pair, &request);
            assert_ne!(reply["reply"], "error", "{stop}: {reply}");
        }
        let row = ends_from(&mut plan, 1, "stopped");
        assert!(row.get("error").is_none() && row["after"].is_array(), "{stop}: {row}");
    }
}

#[test]
fn a_stop_that_could_not_be_saved_still_holds_the_start() {
    for (stop, idle) in [
        ("stop", false),
        ("stop", true),
        ("stop-group", false),
        ("stop-group", true),
    ] {
        let mut plan = chain();
        plan.open(0);
        if idle {
            plan.end_parent(1);
        }
        plan.working.pair.harness.set_session_mode("main", "ask-first");
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        let full = "CREATE TRIGGER full BEFORE UPDATE OF delivery ON task_groups
                 WHEN NEW.delivery='suppressed' BEGIN SELECT RAISE(ABORT,'full'); END;
             CREATE TRIGGER held BEFORE UPDATE OF waits_stopped ON threads BEGIN SELECT RAISE(ABORT,'full'); END";
        plan.working.pair.db.execute_batch(full).unwrap();
        let mut request = json!({"op":stop,"thread":plan.working.parent});
        if stop == "stop-group" {
            request["group"] = plan.row(1)["group"].clone();
        }
        let reply = by_person(&mut plan.working.pair, &request);
        assert_eq!(reply["code"], "storage-error", "{reply}");
        plan.working.pair.harness.set_session_mode("main", FULL);
        plan.waits(1);
        plan.working
            .pair
            .db
            .execute_batch("DROP TRIGGER full; DROP TRIGGER held")
            .unwrap();
        ends_from(&mut plan, 1, "stopped");
    }
}

#[test]
fn the_parent_can_stop_one_waiting_task_and_hears_what_became_of_those_after_it() {
    let mut plan = Plan::new(FULL, "group", &three([&[], &[1], &[2]]));
    let task = json!({"task":plan.ids[1]});
    let read = plan.call("task_result", task.clone());
    let read: Value = serde_json::from_str(read["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        (&read["state"], &read["after"][0]["state"]),
        (&json!("starting"), &json!("working")),
        "{read}"
    );
    assert_eq!(plan.call("cancel_task", task.clone())["ok"], true);
    let stopped = plan.row(1);
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    plan.never_starts(2, &format!("This task waited for {}, which was stopped.", NAMES[1]));
    refused(&plan.call("cancel_task", task.clone()), "This task has already ended.");
    let read = plan.call("task_result", json!({"task":plan.ids[2]}));
    let read: Value = serde_json::from_str(read["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        (&read["state"], &read["prompt_sent"]),
        (&json!("failed"), &json!(false)),
        "{read}"
    );
    plan.finish(0, "Twelve calls.");
    plan.end_parent(1);
    let (text, evidence) = plan.report(2);
    let reported: Vec<_> = evidence.iter().map(|task| task["id"].as_str().unwrap()).collect();
    assert_eq!(reported, plan.ids[..2], "{text}");
}

#[test]
fn a_waiting_task_keeps_its_place_and_an_identical_request_says_what_became_of_it() {
    let mut plan = chain();
    let again = request(
        "each",
        &[step("opencode", "Check the API", &[]), step("claude", "Write it", &[1])],
    );
    let same = |plan: &mut Plan| plan.give(&again)["tasks"][1].clone();
    let waits = same(&mut plan);
    assert_eq!(waits["after"], json!([plan.ids[0]]), "{waits}");
    let one = |key: &str| json!({"key":key,"assignments":[assign("fake")]});
    plan.give(&one("third"));
    let full = plan.call("delegate", one("fourth"));
    refused(&full, "This parent has 0 of 3 places free.");
    plan.finish(0, "Twelve calls.");
    let child = plan.started(1);
    let started = same(&mut plan);
    assert_eq!(started["child"], child, "{started}");
    plan.give(&one("fourth"));

    let mut failed = chain();
    failed.fail(0);
    let reason = "This task waited for “Check the API”, which failed.";
    failed.never_starts(1, reason);
    assert_eq!(same(&mut failed)["refusal"], reason);

    let mut stopped = chain();
    let task = json!({"task":stopped.ids[1]});
    assert_eq!(stopped.call("cancel_task", task)["ok"], true);
    assert_eq!(
        same(&mut stopped)["refusal"],
        "This task was stopped before it started."
    );
}

#[test]
fn a_task_that_ends_unstarted_is_told_in_the_turn_that_heard_of_the_others() {
    let mut plan = chain();
    plan.open(0);
    refresh(&mut plan.working.pair, "claude");
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    let first = plan.takes_notice();
    assert!(
        first.contains("\"outcome\":\"finished\"") && first.contains("1 task waits to start."),
        "{first}"
    );
    answer_models(&mut plan.working.pair, "newer");
    let reason = "This harness does not offer the requested Model in the parent’s folder.";
    plan.never_starts(1, reason);
    let second = plan.takes_notice();
    assert!(second.contains("didn’t start") && second.contains(reason), "{second}");
    assert!(second.contains("No other task is running."), "{second}");

    let mut plan = chain();
    plan.open(0);
    let off = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["claude"]}});
    assert_eq!(by_person(&mut plan.working.pair, &off)["reply"], "ok");
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    plan.never_starts(1, "claude can’t take this work: delegation is off for this harness.");
    while !plan.takes_notice().contains("didn’t start") {}
    let note = plan.notes.pop().unwrap();
    let told = "“Write it” didn’t start. claude can’t take this work: \
                delegation is off for this harness. No other task is running.";
    assert!(note.ends_with(told), "{note}");
}

#[test]
fn a_folder_check_that_never_answers_is_tried_three_times() {
    for unanswered in [2, 3] {
        let mut plan = chain();
        plan.open(0);
        plan.working.pair.service.set_start_again_after(Duration::ZERO);
        plan.working.pair.harness.set_session_mode("main", "ask-first");
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.waits(1);
        until_checked(&mut plan);
        for _ in 0..unanswered {
            plan.working.pair.service.expire_project_checks_for_test();
            plan.wake();
        }
        if unanswered == 3 {
            plan.never_starts(1, "Lever could not check the folder in time. Give it again.");
        } else {
            plan.started(1);
        }
    }
}

#[test]
fn a_start_and_its_brief_wait_while_a_turn_of_the_parent_starts() {
    for started in [false, true] {
        let mut plan = Plan::new(
            FULL,
            "group",
            &[step("opencode", "Check the API", &[]), step("claude", "Write it", &[1])],
        );
        plan.open(0);
        plan.end_parent(1);
        if started {
            plan.ends(0, "Twelve calls.", TurnOutcome::Done);
            plan.started(1);
        }
        change_instance(&mut plan, "fake", |instance| instance["args"] = json!(["again"]));
        let parent = plan.working.parent.clone();
        let sent = json!({"op":"send","thread":parent,"text":"Meanwhile, list the chapters."});
        assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
        if started {
            let child = plan.child(1).unwrap();
            open_on(&mut plan.working, &child, SESSIONS[1], FULL, "sonnet");
            plan.rest();
            let calls = plan.working.pair.harness.calls();
            let prompted =
                |call: &RecordedCall| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if *thread_id == child);
            assert!(!calls.iter().any(prompted), "{calls:?}");
        } else {
            plan.ends(0, "Twelve calls.", TurnOutcome::Done);
            plan.waits(1);
        }
        open_on(&mut plan.working, &parent, "main", FULL, MODEL);
        let child = plan.started(1);
        if !started {
            open_on(&mut plan.working, &child, SESSIONS[1], FULL, "sonnet");
        }
        let prompt = plan.working.prompt_in(&child, 1);
        assert!(prompt.unwrap().contains("Twelve calls."));
    }
}

#[test]
fn a_started_task_warns_of_the_files_it_shares() {
    let mut steps = three([&[], &[], &[1]]);
    for index in [1, 2] {
        steps[index]["files"] = json!(["notes.md"]);
        steps[index]["workspace"] = json!({"type":"root"});
    }
    let mut plan = Plan::new(FULL, "each", &steps);
    assert!(plan.row(1).get("overlaps").is_none());
    plan.finish(0, "Twelve calls.");
    plan.started(2);
    for (index, other) in [(1, "Write the summary"), (2, "Check the tests")] {
        let row = plan.row(index);
        assert!(row["overlaps"].to_string().contains(other), "{row}");
    }
}

#[test]
fn a_target_the_person_chose_stays_theirs_when_the_work_never_starts() {
    let working = parent_on(HarnessKind::OpenCode, FULL);
    let mut given = request(
        "each",
        &[step("opencode", "Check the API", &[]), step("claude", "Write it", &[1])],
    );
    given["op"] = json!("delegate");
    given["thread"] = json!(working.parent);
    given["turn"] = json!(1);
    let mut plan = Plan {
        working,
        ids: Vec::new(),
        shown: Vec::new(),
        notes: Vec::new(),
        told: Vec::new(),
        heard: None,
    };
    let receipt = by_person(&mut plan.working.pair, &given);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let ids = receipt["tasks"].as_array().unwrap().iter();
    plan.ids = ids.map(|task| task["task"].as_str().unwrap().to_owned()).collect();
    plan.working.child = plan.child(0).unwrap();
    plan.fail(0);
    plan.never_starts(1, "This task waited for “Check the API”, which failed.");
    let read = plan.call("task_result", json!({"task":plan.ids[1]}));
    let read: Value = serde_json::from_str(read["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        (&read["person_chose_target"], &read["prompt_sent"]),
        (&json!(true), &json!(false)),
        "{read}"
    );
}

pub(super) fn again(plan: Plan) -> Plan {
    plan.restart(|store, harness, fulcrum, dir, log| {
        serve_fleet(HarnessKind::OpenCode, store, harness, fulcrum, dir, log)
    })
}

fn close_group(plan: &mut Plan) {
    let release = json!({"op":"tasks","thread":plan.working.parent});
    let listed = person(&mut plan.working.pair, &release);
    let tasks: Vec<crowbar_protocol::lever::TaskSummary> = serde_json::from_value(listed["tasks"].clone()).unwrap();
    let action = crowbar_protocol::lever::RecoveryAction::ReturnResults {};
    let request = action.request(&plan.working.parent, &tasks).unwrap();
    let mut request = serde_json::to_value(request).unwrap();
    request["op"] = json!("recover-tasks");
    let reply = by_person(&mut plan.working.pair, &request);
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn after_a_restart_lever_starts_or_ends_the_work_but_wakes_no_parent_until_the_person_decides() {
    for finished in [false, true] {
        for writes in [false, true] {
            let mut plan = chain();
            plan.open(0);
            if finished {
                plan.working.pair.harness.set_session_mode("main", "ask-first");
                plan.ends(0, "Twelve calls.", TurnOutcome::Done);
                plan.waits(1);
            }
            let parent = plan.working.parent.clone();
            let mut plan = again(plan);
            if finished {
                let prompt = plan.open(1);
                assert!(prompt.contains("Twelve calls."), "{prompt}");
                assert!(plan.working.holding_results().is_empty());
                plan.ends(1, "All is well.", TurnOutcome::Done);
            } else {
                plan.never_starts(
                    1,
                    "This task waited for “Check the API”, which was interrupted and can’t be resumed.",
                );
            }
            plan.rest();
            assert_eq!(plan.parent_turns(), "1");
            assert!(plan.shown.is_empty(), "{:?}", plan.shown);
            if writes {
                assert_eq!(plan.working.holding_results(), std::slice::from_ref(&parent));
                let sent = json!({"op":"send","thread":parent,"text":"Where were we?"});
                assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
                open_on(&mut plan.working, &parent, "main", FULL, MODEL);
                assert!(plan.working.prompt_in(&parent, 2).is_some());
                let notice = plan.takes_notice();
                assert!(notice.contains(&plan.ids[1]), "{notice}");
            } else {
                close_group(&mut plan);
                open_on(&mut plan.working, &parent, "main", FULL, MODEL);
                let (text, evidence) = plan.report(2);
                assert_eq!(evidence.len(), 2, "{text}");
                plan.end_parent(2);
                plan.rest();
                assert_eq!(plan.parent_turns(), "2");
            }
        }
    }
}

#[test]
fn closing_a_group_ends_what_still_waits() {
    let mut plan = Plan::new(
        FULL,
        "group",
        &[asks("codex", "commands"), step("claude", "Write it", &[1])],
    );
    plan.end_parent(1);
    let mut plan = again(plan);
    plan.waits(1);
    let row = plan.row(1);
    assert_eq!(row["after"][0]["state"], "interrupted", "{row}");
    close_group(&mut plan);
    plan.never_starts(1, "The group was closed before this task started.");
}

fn two_harnesses(dir: &std::path::Path) -> Value {
    json!({"version":SETTINGS_VERSION,"instances":[
        {"id":"fake","name":"Fake","kind":"opencode","program":"fake-harness","config_dir":dir.join("fake")},
        {"id":"secret","name":"Secret","kind":"acp","program":"secret","sensitive_env":["API_KEY"]},
    ]})
}

pub(super) fn serve_two(
    store: Store,
    harness: &FakeHarnessHandle,
    fulcrum: PathBuf,
    dir: &std::path::Path,
    settings: SettingsManager,
    keyring: &std::sync::Arc<MemoryKeyring>,
) -> Service {
    Service::with_settings(
        store,
        settings,
        Box::new(harness.factory()),
        Box::new(Keyed(keyring.clone())),
        keyring.clone(),
        Some(fulcrum),
        dir.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    )
}

fn working_on_two_harnesses(
    keyring: &std::sync::Arc<MemoryKeyring>,
    settings: impl FnOnce(&std::path::Path) -> SettingsManager,
) -> Working {
    keyring.seed("secret", "API_KEY", "example");
    let mut pair = Pair::build(FULL, None, |store, harness, fulcrum, dir, log| {
        let settings = settings(&dir.0);
        let mut service = serve_two(store, harness, fulcrum.sock.clone(), &dir.0, settings, keyring);
        catalog::settle_instances(&mut service, log);
        service
    });
    pair.harness.send_models_to_the_asker();
    offer_model(&mut pair, "fake", MODEL);
    offer_model(&mut pair, "secret", MODEL);
    Working {
        parent: pair.caller.clone(),
        child: pair.caller.clone(),
        pair,
    }
}

fn on_two_harnesses(
    keyring: &std::sync::Arc<MemoryKeyring>,
    settings: impl FnOnce(&std::path::Path) -> SettingsManager,
) -> Plan {
    let working = working_on_two_harnesses(keyring, settings);
    let steps = [step("fake", "Check the API", &[]), step("secret", "Write it", &[1])];
    let mut plan = Plan::on(working, "each", &steps);
    plan.open(0);
    plan.working.pair.harness.set_session_mode("main", "ask-first");
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    plan.waits(1);
    plan
}

#[test]
fn work_due_after_a_restart_starts_once_its_harness_is_checked_and_unlocked() {
    let keyring = MemoryKeyring::unlocked();
    let settings =
        |dir: &std::path::Path| SettingsManager::in_memory(serde_json::from_value(two_harnesses(dir)).unwrap());
    let mut plan = on_two_harnesses(&keyring, settings);
    for locked in [false, true] {
        keyring.set_locked(locked);
        plan = plan.restart(|store, harness, fulcrum, dir, _| {
            serve_two(store, harness, fulcrum, dir, settings(dir), &keyring)
        });
        let pair = &mut plan.working.pair;
        for _ in 0..3 {
            pair.service.on_wake(&mut pair.log);
        }
        assert_eq!(plan.row(1)["state"], "starting", "{}", plan.states());
        assert_eq!(plan.child(1), None);
    }
    plan.waits(1);
    assert_eq!(plan.row(1)["needs"], "unlock");
    keyring.set_locked(false);
    let pair = &mut plan.working.pair;
    pair.service.on_keyring_changed(&mut pair.log);
    assert!(plan.open(1).contains("Twelve calls."));
}

fn one_project_place(dir: &std::path::Path) -> SettingsManager {
    let mut value = two_harnesses(dir);
    value["delegation"] = json!({"per_project":1});
    SettingsManager::in_memory(serde_json::from_value(value).unwrap())
}

#[test]
fn repeating_a_project_queue_key_shows_the_same_unlock_need_as_the_task() {
    let keyring = MemoryKeyring::unlocked();
    let working = working_on_two_harnesses(&keyring, one_project_place);
    let steps = [assign("fake"), assign("secret")];
    let mut plan = Plan::on(working, "group", &steps);
    plan.open(0);
    let give = request("group", &steps);
    let before = plan.give(&give);
    assert_eq!(before["tasks"][1]["project_limit"], 1);
    assert!(before["tasks"][1].get("needs").is_none());
    keyring.set_locked(true);
    let pair = &mut plan.working.pair;
    pair.service.on_keyring_changed(&mut pair.log);
    plan.until("the harness locks", |plan| plan.row(1)["needs"] == "unlock");
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.waits(1);
    let row = plan.row(1);
    assert_eq!(row["needs"], "unlock");
    let again = plan.give(&give);
    assert_eq!(again["tasks"][1]["task"], row["id"]);
    assert_eq!(again["tasks"][1]["project_limit"], 1);
    assert_eq!(again["tasks"][1]["needs"], row["needs"], "{again}");
    keyring.set_locked(false);
    let pair = &mut plan.working.pair;
    pair.service.on_keyring_changed(&mut pair.log);
    plan.open(1);
    let started = plan.give(&give);
    assert!(started["tasks"][1].get("needs").is_none());
    assert_eq!(started["tasks"][1]["child"], plan.child(1).unwrap());
    assert_eq!(plan.working.pair.count("tasks"), 2);
}

#[test]
fn a_locked_order_leaves_the_project_place_available_to_a_group_that_needs_it_now() {
    let keyring = MemoryKeyring::unlocked();
    let plan = on_two_harnesses(&keyring, one_project_place);
    keyring.set_locked(true);
    let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
        let mut service = serve_two(store, harness, fulcrum, dir, one_project_place(dir), &keyring);
        catalog::settle_instances(&mut service, log);
        service
    });
    plan.until("the order needs an unlock", |plan| plan.row(1)["needs"] == "unlock");
    let pair = &mut plan.working.pair;
    pair.harness.take_calls();
    pair.harness.send_models_to_the_asker();
    refresh(pair, "fake");
    answer_models(pair, MODEL);
    let offered = project_reply(&mut pair.service, &mut pair.log, 3);
    assert_eq!(offered["reply"], "models", "{offered}");
    let query = json!({"op":"delegate-targets","thread":pair.target});
    let listed = by_person(pair, &query);
    assert_eq!(
        listed["capacity"]["project"],
        json!({"limit":1,"active":0,"queued":0}),
        "{listed}"
    );
    let send = json!({"op":"delegate","thread":pair.target,"turn":1,"key":"together","messages":true,
        "assignments":[assign("fake")]});
    let given = by_person(pair, &send);
    let child = given["tasks"][0]["child"].as_str().unwrap_or_else(|| panic!("{given}"));
    let prompt = plan.working.opens(child, 1, MODEL);
    assert!(prompt.contains("Check with fake."), "{prompt}");
    assert_eq!(plan.row(1)["needs"], "unlock");
    assert!(plan.child(1).is_none());
}

#[test]
fn a_start_waits_until_lever_has_read_changed_settings_and_ends_when_it_cannot_read_them() {
    for readable in [true, false] {
        let mut file = PathBuf::new();
        let mut plan = on_two_harnesses(&MemoryKeyring::unlocked(), |dir| {
            file = dir.join("lever.json");
            std::fs::write(&file, two_harnesses(dir).to_string()).unwrap();
            SettingsManager::from_file(file.clone())
        });
        let mut changed: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        changed["delegation"] = json!({"when":"whenever-useful"});
        let text = if readable { changed.to_string() } else { "{".into() };
        std::fs::write(&file, text).unwrap();
        plan.working.pair.harness.set_session_mode("main", FULL);
        plan.waits(1);
        let pair = &mut plan.working.pair;
        pair.service.on_settings_changed(&mut pair.log);
        if readable {
            plan.started(1);
        } else {
            plan.never_starts(
                1,
                "Secret can’t take this work: check Lever Settings before delegating.",
            );
        }
    }
}

#[test]
fn a_changed_harness_whose_models_show_its_sign_in_is_read_again_before_the_start() {
    let mut plan = on_two_harnesses(&MemoryKeyring::unlocked(), |dir| {
        let mut settings = two_harnesses(dir);
        settings["instances"][1]["kind"] = json!("opencode");
        settings["instances"][1]["name"] = json!("Signed out");
        SettingsManager::in_memory(serde_json::from_value(settings).unwrap())
    });
    change_instance(&mut plan, "secret", |instance| instance["args"] = json!(["again"]));
    plan.working.pair.harness.take_calls();
    plan.working.pair.harness.set_session_mode("main", FULL);
    plan.until("Lever starts the harness", |plan| {
        let calls = plan.working.pair.harness.calls();
        calls.iter().any(|call| matches!(call, RecordedCall::Spawn { .. }))
    });
    answer_models(&mut plan.working.pair, MODEL);
    plan.started(1);
}

#[test]
fn lever_goes_on_while_the_keyring_is_slow_to_give_the_sign_in_of_a_harness_it_reads() {
    for reads in [true, false] {
        let keyring = MemoryKeyring::unlocked();
        let mut plan = on_two_harnesses(&keyring, |dir| {
            let mut settings = two_harnesses(dir);
            settings["instances"][1]["kind"] = json!("opencode");
            SettingsManager::in_memory(serde_json::from_value(settings).unwrap())
        });
        change_instance(&mut plan, "secret", |instance| instance["args"] = json!(["again"]));
        plan.working.pair.harness.take_calls();
        plan.working.pair.service.set_start_again_after(Duration::ZERO);
        let (release, gate) = std::sync::mpsc::channel();
        keyring.delay_next_read(gate);
        if !reads {
            keyring.fail_next(crowbar_lever::keyring::KeyringError::Failed("Not now.".into()));
        }
        plan.working.pair.harness.set_session_mode("main", FULL);
        let begun = Instant::now();
        plan.rest();
        plan.working.pair.service.on_peer_gone(99);
        plan.waits(1);
        assert!(begun.elapsed() < Duration::from_secs(50), "{:?}", begun.elapsed());
        let spawned = |call: &RecordedCall| matches!(call, RecordedCall::Spawn { .. });
        assert!(!plan.working.pair.harness.calls().iter().any(spawned), "{reads}");
        release.send(()).unwrap();
        answer_models(&mut plan.working.pair, MODEL);
        plan.started(1);
    }
}

#[test]
fn a_waiting_task_goes_with_its_parent_and_not_with_a_child_that_became_independent() {
    for deleted in [false, true] {
        let mut plan = chain();
        plan.open(0);
        assert_eq!(plan.working.promote()["reply"], "ok");
        plan.waits(1);
        if !deleted {
            plan.ends(0, "Twelve calls.", TurnOutcome::Done);
            assert!(plan.open(1).contains("Twelve calls."));
            continue;
        }
        let parent = plan.working.parent.clone();
        plan.end_parent(1);
        let delete = json!({"op":"delete","thread":parent});
        let pair = &mut plan.working.pair;
        let reply = pair
            .service
            .handle_request(PERSON, true, false, &delete, &mut pair.log)
            .reply;
        assert!(reply.is_none(), "{reply:?}");
        pair.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: parent.clone(),
            result: Ok(()),
        });
        plan.rest();
        assert_eq!(
            plan.working
                .text("SELECT count(*)||'' FROM tasks WHERE id=?1", &plan.ids[1]),
            "0"
        );
        let child = std::mem::take(&mut plan.working.child);
        plan.working.end(&child, 1);
        plan.rest();
        assert_eq!(
            plan.working
                .text("SELECT count(*)||'' FROM threads WHERE title=?1", "Write it"),
            "0"
        );
    }
}

#[test]
fn a_parent_that_moves_gives_what_was_approved_only_where_its_new_access_covers_it() {
    for mode in [FULL, "ask-first"] {
        let steps = [asks("claude", "files-only"), step("claude", "Write it", &[1])];
        let mut plan = Plan::new(FULL, "group", &steps);
        plan.open(0);
        plan.end_parent(1);
        let parent = plan.working.parent.clone();
        let sent = json!({"op":"send","thread":parent,"text":"Go on here.","instance":"antigravity",
            "model":"gemini-4-neon","mode":mode});
        assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.waits(1);
        let pair = &mut plan.working.pair;
        offer_high(pair, "moved");
        pair.harness.set_session_mode("moved", mode);
        pair.selected(HarnessEvent::Initialized);
        let mut catalog = one_model_catalog("gemini-4-neon");
        catalog.modes = vec![mode.into()];
        pair.selected(HarnessEvent::SessionReady {
            thread_id: parent.clone(),
            session_id: "moved".into(),
            afresh: false,
            catalog: Some(catalog),
            current_model: Some("gemini-4-neon".into()),
        });
        assert!(plan.working.prompt_in(&parent, 2).is_some());
        let on = plan
            .working
            .text("SELECT session_instance||' '||mode FROM threads WHERE id=?1", &parent);
        assert_eq!(on, format!("antigravity {mode}"));
        if mode == FULL {
            let child = plan.started(1);
            assert_eq!(plan.working.text("SELECT mode FROM threads WHERE id=?1", &child), FULL);
        } else {
            plan.never_starts(
                1,
                "The parent’s access changed after this work was given. Give it again.",
            );
        }
    }
}

#[test]
fn a_report_says_that_tasks_after_interrupted_work_stay_on_hold() {
    let reader = with("codex", &json!({"access":"commands"}));
    let steps = [
        reader,
        step("claude", "Check the tests", &[]),
        step("claude", "Write it", &[1]),
    ];
    let mut plan = Plan::new(FULL, "each", &steps);
    plan.open(0);
    plan.open(1);
    plan.end_parent(1);
    let reader = plan.child(0).unwrap();
    plan.working.pair.harness.mark_exited(&reader);
    plan.until("the reader is interrupted", |plan| {
        plan.row(0)["state"] == "interrupted"
    });
    plan.waits(2);
    plan.ends(1, "Nine tests pass.", TurnOutcome::Done);
    let (text, evidence) = plan.report(2);
    assert_eq!(evidence.len(), 1, "{text}");
    let held = format!(
        "1 task waits to start. Lever reports each one when it ends. Answer with what you have and finish your turn to wait. \
         Interrupted work waits for the person’s decision: {}. Tell them. Tasks that wait for it stay on hold.",
        plan.ids[0]
    );
    assert!(text.contains(&held), "{text}");
}

#[test]
fn delegate_timers_are_refused_before_approval_and_leave_nothing_to_run_after_restart() {
    for mode in ["ask-first", FULL] {
        let mut work = Working::new(mode);
        work.act_as_child();
        if mode == "ask-first" {
            work.pair.harness.require_bridge_confirmation();
        }
        cannot_schedule(&mut work, "child");
        let child = work.child.clone();
        work.end(&child, 1);
        for _ in 0..2 {
            work = work.restart();
            let pair = &mut work.pair;
            pair.service.on_wake(&mut pair.log);
            assert_eq!(pair.count("waits"), 0);
            assert_eq!(pair.count("turns WHERE origin='wait'"), 0);
            assert!(
                !pair
                    .harness
                    .calls()
                    .iter()
                    .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child))
            );
        }
    }
}

#[test]
fn a_person_can_schedule_in_an_attached_or_promoted_child() {
    for independent in [false, true] {
        let mut work = Working::new(FULL);
        let child = work.child.clone();
        work.end(&child, 1);
        if independent {
            assert_eq!(work.promote()["reply"], "ok");
        }
        work.follows_up(&child, 2);
        work.act_as_child();
        let waits = time_waits();
        let count = i64::try_from(waits.len()).unwrap();
        for time in waits {
            let reply = work.asks("child", "set_wait", time).unwrap_err();
            assert_eq!(reply["ok"], true, "{reply}");
        }
        assert_eq!(work.pair.count("waits WHERE kind='time'"), count);
        assert_eq!(work.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
    }
}

#[test]
fn a_repeating_event_keeps_its_assignment_after_restart_and_cannot_schedule_a_timer() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.working.wait_for_notification(&child, "Check the chapter.", true);
    plan.working.finishes(&child, 1);
    plan.rest();
    let mut plan = again(plan);
    plan.working.notify_wait(&child);
    plan.until("the notification starts a turn", |p| {
        p.working.pair.count("turns WHERE origin='wait'") == 1
    });
    plan.working.opens(&child, 2, MODEL);
    let owner =
        "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number=2";
    assert_eq!(plan.working.text(owner, &child), plan.ids[0]);
    plan.working.turn_to(&child);
    cannot_schedule(&mut plan.working, &child);
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(
        plan.working
            .pair
            .harness
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child))
            .count(),
        1
    );
    let mut plan = again(plan);
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 1);
    assert_eq!(
        plan.working
            .pair
            .count("waits WHERE kind='notification_arrived' AND turns=1"),
        1
    );
    assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), 0);
}

#[test]
fn harness_permission_never_asks_or_approves_a_delegates_timer() {
    for covered in [false, true] {
        let mut work = Working::new(FULL);
        let pair = &mut work.pair;
        if covered {
            pair.harness.cover_requests_in(FULL);
        }
        let timer = json!({"on":"time","every_minutes":30,"note":"Check the chapter."});
        let event = json!({"on":"notification_arrived","note":"Check the chapter."});
        for (handle, thread, kind, title, args, permitted) in [
            (1, &work.child, "set_wait", "Wait", &timer, false),
            (2, &work.child, "other", "crowbar_set_wait", &timer, false),
            (3, &work.child, "set_wait", "Wait", &event, true),
            (4, &work.parent, "other", "crowbar_set_wait", &timer, true),
        ] {
            let asked = wait_permission(pair, thread, handle, kind, title, args);
            assert_eq!(asked, permitted && !covered, "{handle} {covered}");
        }
        let mut expected = vec![(1, None), (2, None)];
        if covered {
            expected.extend([(3, Some("once".into())), (4, Some("once".into()))]);
        }
        assert_eq!(permission_answers(&pair.harness), expected);
        assert_eq!(
            pair.count("requests WHERE state='waiting'"),
            if covered { 0 } else { 2 }
        );
    }
}

pub(super) fn wait_permission(
    pair: &mut Pair,
    thread: &str,
    handle: u64,
    kind: &str,
    title: &str,
    args: &Value,
) -> bool {
    pair.harness.push_event(HarnessEvent::PermissionRequested {
        thread_id: thread.into(),
        harness_subagent_id: None,
        subagent_title: None,
        handle,
        harness_call_id: format!("wait-{handle}"),
        kind: Some(kind.into()),
        title: title.into(),
        detail: Some(args.to_string()),
        path: None,
        answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())],
        questions: Vec::new(),
    });
    let effects = pair.service.on_harness_readable(&mut pair.log);
    effects.broadcasts.iter().any(|e| e.message["event"] == "request")
}

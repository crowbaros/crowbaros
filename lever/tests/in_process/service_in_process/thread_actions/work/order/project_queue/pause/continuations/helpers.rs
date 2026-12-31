use super::*;

#[test]
fn group_pause_keeps_a_helpers_permission_beside_a_later_access_choice() {
    helper_with_access_choice(true, false);
}

#[test]
fn group_pause_keeps_a_helpers_permission_that_arrives_while_choosing_access() {
    helper_with_access_choice(false, false);
}

#[test]
fn group_pause_keeps_a_helpers_permission_beside_an_access_choice_during_a_report() {
    helper_with_access_choice(true, true);
}

fn helper_and_choice(earlier: bool) -> (Plan, String, Value, Value) {
    let request = |plan: &mut Plan, middle: &str| {
        let pair = &mut plan.working.pair;
        ask_from_task_helper(&mut pair.service, &pair.harness, &mut pair.log, middle)
    };
    let (mut plan, middle, _) = nested_group_on(HarnessKind::ClaudeCode);
    plan.working.finishes(&middle, 1);
    plan.working.pair.harness.allow_prompts_during_subagent_requests();
    plan.working.pair.harness.report_own_turns();
    let helper = earlier.then(|| request(&mut plan, &middle));
    let follow = json!({"op":"send","thread":middle,"text":"Check again","mode":"auto"});
    let sent = person(&mut plan.working.pair, &follow);
    assert_eq!(sent["turn"], 2, "{sent}");
    plan.until("the follow-up waits for Auto", |p| {
        p.working.pair.harness.calls().iter().any(|call| {
            matches!(call, RecordedCall::SetSessionMode { thread_id, turn: Some(2), .. } if thread_id == &middle)
        })
    });
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode(&middle, FULL);
    pair.harness.push_event(HarnessEvent::ModeSetFailed {
        thread_id: middle.clone(),
        turn: Some(2),
        message: "Auto is unavailable.".into(),
    });
    pair.service.on_harness_readable(&mut pair.log);
    let helper = helper.unwrap_or_else(|| request(&mut plan, &middle));
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 2);
    let modes = plan.working.text(
        "SELECT group_concat(r.turn_number||'/'||c.mode||'/'||t.mode, ',') FROM requests r
          JOIN turns c ON c.thread_id=r.thread_id AND c.turn_number=r.turn_number
          JOIN threads t ON t.id=r.thread_id
          WHERE r.thread_id=?1 AND r.subagent_id IS NOT NULL AND r.state='waiting'",
        &middle,
    );
    assert_eq!(modes, "1/full-access/auto");
    let choice = plan.working.text(
        "SELECT id FROM requests WHERE thread_id=?1 AND kind='choose-access' AND state='waiting'",
        &middle,
    );
    let choose = json!({"op":"answer","thread":middle,"request":choice,"answer":"ask-first"});
    let answer = json!({"op":"answer","thread":middle,"request":helper,"answer":"once"});
    (plan, middle, answer, choose)
}

fn helper_with_access_choice(earlier: bool, report: bool) {
    let (mut plan, middle, answer, choose) = helper_and_choice(earlier);
    if report {
        let pair = &mut plan.working.pair;
        pair.harness.push_event(HarnessEvent::OwnTurnBegan {
            thread_id: middle.clone(),
            message: String::new(),
            source: crowbar_lever::harness::OwnTurnSource::Report {
                turn: 1,
                reference: "report-1".into(),
            },
        });
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(plan.working.turn_state(&middle, 3), "working");
        assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 2);
    }
    change(&mut plan, "pause-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    if !report {
        let project = clear_project(&plan);
        assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
        restore_project(&plan, &project);
        for mode in ["unknown", FULL] {
            let pair = &mut plan.working.pair;
            pair.harness.set_session_mode(&middle, mode);
            pair.service.on_harness_readable(&mut pair.log);
            if mode == "unknown" {
                assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
            }
        }
    }
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 2);
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(person(&mut plan.working.pair, &choose)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
    if report {
        plan.working.pair.harness.push_event(HarnessEvent::OwnTurnFinished {
            thread_id: middle.clone(),
            outcome: TurnOutcome::Done,
        });
        plan.rest();
    }
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(follow_up_prompts(&plan, &middle), 1);
}

#[test]
fn group_pause_keeps_a_restored_access_choice_after_its_helper_is_interrupted() {
    for stop in [false, true] {
        let (mut plan, middle, _, choose) = helper_and_choice(true);
        change(&mut plan, "pause-group");
        let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
            serve_fleet(HarnessKind::ClaudeCode, store, harness, fulcrum, dir, log)
        });
        assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 1);
        assert_eq!(person(&mut plan.working.pair, &choose)["code"], "refused");
        if stop {
            change(&mut plan, "stop-group");
            plan.rest();
            assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 0);
            assert_eq!(follow_up_prompts(&plan, &middle), 0);
            continue;
        }
        let project = clear_project(&plan);
        assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
        restore_project(&plan, &project);
        change(&mut plan, "resume-group");
        assert_eq!(person(&mut plan.working.pair, &choose)["reply"], "ok");
        open_on(&mut plan.working, &middle, &middle, "ask-first", MODEL);
        assert!(plan.working.prompt_in(&middle, 2).is_some());
        assert_eq!(follow_up_prompts(&plan, &middle), 1);
    }
}

#[test]
fn group_pause_keeps_a_reports_question_during_an_access_choice() {
    for mode in [FULL, "ask-first"] {
        report_request(mode, "question");
    }
}

#[test]
fn group_pause_keeps_a_reports_permission_during_an_access_choice() {
    for mode in ["ask-first", FULL] {
        report_request(mode, "command");
    }
}

fn paused_report(mode: &str) -> (Plan, String, Value) {
    let (mut plan, middle, choose) = waiting_for_access();
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode(&middle, mode);
    pair.harness.report_own_turns();
    pair.harness.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: middle.clone(),
        message: String::new(),
        source: crowbar_lever::harness::OwnTurnSource::Report {
            turn: 1,
            reference: "report-1".into(),
        },
    });
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(plan.working.turn_state(&middle, 3), "working");
    assert_eq!(
        plan.working
            .text("SELECT mode FROM turns WHERE thread_id=?1 AND turn_number=3", &middle),
        mode
    );
    change(&mut plan, "pause-group");
    (plan, middle, choose)
}

#[test]
fn group_pause_keeps_a_helpers_request_after_a_report_ends_beside_an_access_choice() {
    for mode in [FULL, "ask-first"] {
        let (mut plan, middle, choose) = paused_report(mode);
        let pair = &mut plan.working.pair;
        pair.harness.allow_prompts_during_subagent_requests();
        let helper = ask_from_task_helper(&mut pair.service, &pair.harness, &mut pair.log, &middle);
        let answer = json!({"op":"answer","thread":middle,"request":helper,"answer":"once"});
        pair.harness.push_event(HarnessEvent::OwnTurnFinished {
            thread_id: middle.clone(),
            outcome: TurnOutcome::Done,
        });
        plan.rest();
        assert_eq!(plan.working.turn_state(&middle, 3), "done");
        assert_eq!(
            plan.working
                .pair
                .count("requests WHERE state='waiting' AND turn_number=3"),
            1
        );
        assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
        change(&mut plan, "resume-group");
        assert_eq!(approvals(&plan), 0);
        assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
        assert_eq!(person(&mut plan.working.pair, &choose)["reply"], "ok");
        assert_eq!(approvals(&plan), 1);
        assert!(plan.working.prompt_in(&middle, 2).is_some());
        assert_eq!(follow_up_prompts(&plan, &middle), 1);
    }
}

fn report_request(mode: &str, kind: &str) {
    let (mut plan, middle, choose) = paused_report(mode);
    let mut event = permission(&middle, 91);
    if let HarnessEvent::PermissionRequested { kind: request, .. } = &mut event {
        *request = Some(kind.into());
    }
    let pair = &mut plan.working.pair;
    pair.harness.push_event(event);
    let asked = pair.service.on_harness_readable(&mut pair.log);
    let request = asked
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap();
    assert_eq!(request.message["turn"], 3);
    let answer = json!({"op":"answer","thread":middle,"request":request.message["request"],"answer":"once"});
    assert_eq!(person(pair, &answer)["code"], "refused");
    assert_eq!(pair.count("requests WHERE state='waiting'"), 2);
    pair.harness
        .set_session_mode(&middle, if mode == FULL { "ask-first" } else { FULL });
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(pair.count("requests WHERE state='waiting'"), 2);
    let denied = control(&mut plan, "resume-group");
    assert_eq!(denied["code"], "refused", "{denied}");
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode(&middle, mode);
    pair.service.on_harness_readable(&mut pair.log);
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
    assert_eq!(person(&mut plan.working.pair, &choose)["reply"], "ok");
    plan.working.pair.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: middle.clone(),
        outcome: TurnOutcome::Done,
    });
    plan.rest();
    plan.working.pair.harness.push_event(HarnessEvent::ModeSet {
        thread_id: middle.clone(),
        turn: Some(2),
    });
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(follow_up_prompts(&plan, &middle), 1);
}

#[test]
fn group_pause_keeps_a_narrower_helpers_permission_after_access_was_widened() {
    let (mut plan, middle, _) = nested_group_on(HarnessKind::ClaudeCode);
    plan.working.finishes(&middle, 1);
    plan.working.pair.harness.allow_prompts_during_subagent_requests();
    plan.working.pair.harness.report_own_turns();
    let send = |plan: &mut Plan, mode: &str, turn: u64| {
        let sent = person(
            &mut plan.working.pair,
            &json!({"op":"send","thread":middle,"text":"Check again","mode":mode}),
        );
        assert_eq!(sent["turn"], turn, "{sent}");
    };
    send(&mut plan, "ask-first", 2);
    plan.working.prompt_in(&middle, 2).unwrap();
    plan.working.finishes(&middle, 2);
    let pair = &mut plan.working.pair;
    let helper = ask_from_task_helper(&mut pair.service, &pair.harness, &mut pair.log, &middle);
    assert_eq!(pair.count("requests WHERE turn_number=2 AND state='waiting'"), 1);
    send(&mut plan, FULL, 3);
    plan.working.prompt_in(&middle, 3).unwrap();
    plan.working.finishes(&middle, 3);
    send(&mut plan, "auto", 4);
    plan.until("the next follow-up waits for Auto", |p| {
        p.working.pair.harness.calls().iter().any(|call| {
            matches!(call, RecordedCall::SetSessionMode { thread_id, turn: Some(4), .. } if thread_id == &middle)
        })
    });
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode(&middle, FULL);
    pair.harness.push_event(HarnessEvent::ModeSetFailed {
        thread_id: middle.clone(),
        turn: Some(4),
        message: "Auto is unavailable.".into(),
    });
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(pair.count("requests WHERE state='waiting'"), 2);
    let answer = json!({"op":"answer","thread":middle,"request":helper,"answer":"once"});
    change(&mut plan, "pause-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
}

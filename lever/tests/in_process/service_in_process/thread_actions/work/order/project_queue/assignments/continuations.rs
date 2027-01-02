use super::*;

mod helpers;
mod interrupted;
mod private_input;
mod read_only;
mod reports;

pub(super) fn clear_project(plan: &Plan) -> String {
    let parent = &plan.working.parent;
    let project = plan.working.text("SELECT project_id FROM threads WHERE id=?1", parent);
    assert!(!project.is_empty());
    plan.working
        .pair
        .db
        .execute(
            "UPDATE threads SET project_id=NULL,project_choices=NULL,project_state='matched' WHERE id=?1",
            [parent],
        )
        .unwrap();
    project
}

#[test]
fn a_carried_report_accepts_one_answer_to_its_request() {
    let (mut plan, middle, child) = nested_group();
    plan.working.finishes(&middle, 1);
    plan.working.finishes(&child, 1);
    plan.working.prompt_in(&middle, 2).unwrap();
    assert_eq!(plan.row(0)["child"]["turn"], 2);
    let answer = ask(&mut plan, 0);
    approve_once(&mut plan, &answer);
}

fn recovered_request() -> (Plan, String, Value) {
    let mut plan = Plan::new(FULL, "group", &[asks("opencode", "files-only")]);
    let parent = plan.working.parent.clone();
    let child = plan.child(0).unwrap();
    let model = plan.row(0)["model"].as_str().unwrap().to_owned();
    plan.working.opens(&child, 1, &model);
    plan.working.breaks_off(&child, 1);
    plan.working.sends_again(&parent, &child);
    plan.working.opens(&child, 2, &model);
    let answer = ask(&mut plan, 0);
    (plan, child, answer)
}

#[test]
fn a_recovered_assignment_accepts_one_answer_to_its_request() {
    let (mut plan, _, answer) = recovered_request();
    approve_once(&mut plan, &answer);
}

#[test]
fn a_recovered_read_only_request_can_be_answered_after_the_prompt_ends() {
    let (mut plan, child, answer) = recovered_request();
    plan.working.finishes(&child, 2);
    approve_once(&mut plan, &answer);
}

fn verify_follow_up_request(plan: &mut Plan, middle: &str) {
    let pair = &mut plan.working.pair;
    pair.harness.push_event(permission(middle, 85));
    pair.service.on_harness_readable(&mut pair.log);
    let request = plan.working.text(
        "SELECT id FROM requests WHERE thread_id=?1 AND turn_number=2 AND state='waiting'",
        middle,
    );
    assert!(!request.is_empty());
    let answer = json!({"op":"answer","thread":middle,"request":request,"answer":"once"});
    approve_once(plan, &answer);
}

#[test]
fn a_follow_up_accepts_one_answer_to_its_request() {
    let (mut plan, middle, _) = nested_group();
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    verify_follow_up_request(&mut plan, &middle);
}

fn open_share(plan: &mut Plan, child: &str) -> Value {
    let session = plan.working.turn_to(child);
    let pair = &mut plan.working.pair;
    let call = tool(pair, &session, "read_clipboard", json!({}));
    let outcome = pair
        .service
        .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    outcome
        .broadcasts
        .iter()
        .find(|event| event.message["event"] == "share-request")
        .expect("an inline Share request")
        .message["request"]
        .clone()
}

#[test]
fn group_stop_keeps_the_later_turns_automatic_permission() {
    let (mut plan, child) = activity::personal_turn_beside_command();
    plan.working.pair.harness.cover_requests_in(FULL);
    for expected in 1..=2 {
        if expected == 2 {
            stop_group_ok(&mut plan);
        }
        let pair = &mut plan.working.pair;
        pair.harness.push_event(permission(&child, 78 + expected as u64));
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(approvals(&plan), expected);
    }
}

#[test]
fn group_stop_keeps_the_later_turns_share_answerable() {
    let (mut plan, child) = activity::personal_turn_beside_command();
    let request = open_share(&mut plan, &child);
    stop_group_ok(&mut plan);
    let answer = json!({"op":"answer-share","thread":child,"request":request,"answer":"no"});
    let reply = by_person(&mut plan.working.pair, &answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn group_stop_keeps_the_later_turns_private_request_answerable() {
    let (mut plan, child) = activity::personal_turn_beside_command();
    let card = private_input::deferred_input(&mut plan, &child);
    stop_group_ok(&mut plan);
    let answer = json!({"op":"answer-secret","thread":child,"request":card["request"],"values":null});
    let reply = by_person(&mut plan.working.pair, &answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn a_withdrawn_share_rejects_a_late_answer() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    let request = open_share(&mut plan, &child);
    let answer = json!({"op":"answer-share","thread":child,"request":request,"answer":"no"});
    let pair = &mut plan.working.pair;
    pair.service.on_peer_gone(TOOL);
    assert_eq!(by_person(pair, &answer)["code"], "no-request");
}

#[test]
fn reading_an_interrupted_result_fails_its_dependent() {
    let mut plan = limited(&[step("fake", "Find", &[]), step("fake", "Check", &[1])]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.working.breaks_off(&child, 1);
    let task = plan.ids[0].clone();
    assert_eq!(plan.row(1)["state"], "starting");
    assert_eq!(plan.call("task_result", json!({"task":task}))["ok"], true);
    assert_eq!(plan.row(1)["state"], "failed");
}

fn promote_during_folder_check(plan: &mut Plan) {
    let pair = &mut plan.working.pair;
    pair.service.on_wake(&mut pair.log);
    pair.service.expire_project_checks_for_test();
    let promoted = plan.working.promote();
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let pair = &mut plan.working.pair;
    assert!(pair.service.start_prompt_checks_for_test(&mut pair.log).is_empty());
}

pub(super) fn follow_up_prompts(plan: &Plan, thread: &str) -> usize {
    plan.working
        .pair
        .harness
        .calls()
        .iter()
        .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, turn: 2, .. } if thread_id == thread))
        .count()
}

fn follow_up_waiting_for_mode(mode: &str) -> (Plan, String) {
    let kind = if mode == "auto" {
        HarnessKind::ClaudeCode
    } else {
        HarnessKind::OpenCode
    };
    let (mut plan, middle, _) = nested_group_on(kind);
    plan.working.finishes(&middle, 1);
    let pair = &mut plan.working.pair;
    let follow = json!({"op":"send","thread":middle,"text":"And chapter two?","mode":mode});
    let sent = person(pair, &follow);
    assert_eq!(sent["reply"], "sent", "{sent}");
    plan.until("the follow-up waits for its mode", |p| {
        p.working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SetSessionMode { thread_id, turn: Some(2), .. } if thread_id == &middle))
    });
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    (plan, middle)
}

#[test]
fn a_helper_keeps_its_request_during_a_more_restricted_follow_up() {
    resume_helper_with_less_access(false);
}

#[test]
fn a_helper_keeps_its_request_after_a_more_restricted_follow_up() {
    resume_helper_with_less_access(true);
}

fn resume_helper_with_less_access(ended: bool) {
    let (mut plan, middle, _) = nested_group_on(HarnessKind::ClaudeCode);
    plan.working.finishes(&middle, 1);
    let pair = &mut plan.working.pair;
    pair.harness.allow_prompts_during_subagent_requests();
    pair.harness.report_own_turns();
    let request = ask_from_task_helper(&mut pair.service, &pair.harness, &mut pair.log, &middle);
    assert_eq!(pair.count("requests WHERE turn_number=1 AND state='waiting'"), 1);
    let follow = json!({"op":"send","thread":middle,"text":"Check again","mode":"ask-first"});
    let sent = person(&mut plan.working.pair, &follow);
    assert_eq!(sent["turn"], 2, "{sent}");
    plan.working.prompt_in(&middle, 2).unwrap();
    if ended {
        plan.working.finishes(&middle, 2);
    }
    let answer = json!({"op":"answer","thread":middle,"request":request,"answer":"once"});
    approve_once(&mut plan, &answer);
    assert_eq!(
        plan.working.text("SELECT mode FROM threads WHERE id=?1", &middle),
        "ask-first"
    );
}

#[test]
fn promotion_keeps_a_follow_up_waiting_for_its_mode() {
    let (mut plan, middle) = follow_up_waiting_for_mode("ask-first");
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    let promoted = plan.working.promote();
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let prompt = plan.working.prompt_in(&middle, 2);
    assert!(
        prompt.is_some(),
        "{}",
        plan.working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &middle)
    );
    assert_eq!(follow_up_prompts(&plan, &middle), 1);
    assert_eq!(plan.row(0)["independent"], true);
}

#[test]
fn an_attached_follow_up_cannot_enter_another_threads_sender_authorization_queue() {
    let (mut plan, middle, _) = nested_group();
    plan.working.finishes(&middle, 1);
    let parent = plan.working.parent.clone();
    plan.working.turn_to(&parent);
    let pair = &mut plan.working.pair;
    let send = pair.call(json!({"thread_id":middle,"message":"And chapter two?","delivery":"auto"}));
    let reply = pair.response(&send);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["text"].as_str().unwrap().contains("independent thread"),
        "{reply}"
    );
    assert_eq!(pair.count("turns WHERE turn_number=2"), 0);
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
}

#[test]
fn a_queued_message_is_delivered_once_after_the_assignment_turn_ends() {
    for nested in [false, true] {
        let (mut plan, middle) = queued_message(nested);
        plan.working.finishes(&middle, 1);
        assert!(plan.working.prompt_in(&middle, 2).is_some());
        plan.rest();
        assert_eq!(follow_up_prompts(&plan, &middle), 1);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    }
}

fn queued_message(nested: bool) -> (Plan, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    if nested {
        plan.working.child_of(&middle, "index", &assign("fake"));
    }
    queue(&mut plan, &middle, "Check the summary.");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    (plan, middle)
}

fn resume_personal_turn(plan: &mut Plan, middle: &str) {
    clear_project(plan);
    open_on(&mut plan.working, middle, middle, FULL, MODEL);
    assert!(plan.working.prompt_in(middle, 4).is_some());
    assert_eq!(
        plan.working
            .pair
            .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=4"),
        0
    );
}

pub(super) fn without_harness(plan: Plan) -> Plan {
    plan.restart(|store, harness, fulcrum, dir, _| {
        Service::new(
            store,
            None,
            Box::new(harness.factory()),
            None,
            Some(fulcrum),
            dir.join("tool.sock"),
            DEFAULT_IDLE_TIMEOUT,
            DEFAULT_STOP_TIMEOUT,
            DEFAULT_WAKE_QUIET,
            DEFAULT_DISCOVERY_DEBOUNCE,
        )
    })
}

#[test]
fn a_group_stop_drops_a_queued_message() {
    let (mut plan, middle) = queued_message(false);
    stop_group_ok(&mut plan);
    plan.rest();
    assert!(plan.working.told_to_stop(&middle));
    plan.working.stops(&middle, 1);
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
}

#[test]
fn a_follow_up_that_uses_less_access_can_answer_its_own_request() {
    let (mut plan, middle) = follow_up_waiting_for_mode("ask-first");
    plan.working.pair.harness.push_event(HarnessEvent::ModeSet {
        thread_id: middle.clone(),
        turn: Some(2),
    });
    plan.working.prompt_in(&middle, 2).unwrap();
    verify_follow_up_request(&mut plan, &middle);
}

#[test]
fn an_access_choice_on_a_follow_up_can_resume_before_the_mode_is_known() {
    resume_access_choice(AccessReport::None);
}

#[test]
fn an_access_choice_survives_a_harness_report() {
    resume_access_choice(AccessReport::Ended);
}

#[test]
fn a_pending_access_choice_waits_for_a_harness_report_to_end() {
    resume_access_choice(AccessReport::Running);
}

fn waiting_for_access() -> (Plan, String, Value) {
    let (mut plan, middle) = follow_up_waiting_for_mode("auto");
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode(&middle, FULL);
    pair.harness.push_event(HarnessEvent::ModeSetFailed {
        thread_id: middle.clone(),
        turn: Some(2),
        message: "Auto is unavailable.".into(),
    });
    pair.service.on_harness_readable(&mut pair.log);
    let request = plan.working.text(
        "SELECT id FROM requests WHERE thread_id=?1 AND kind='choose-access' AND state='waiting'",
        &middle,
    );
    assert!(!request.is_empty());
    let answer = json!({"op":"answer","thread":middle,"request":request,"answer":"ask-first"});
    (plan, middle, answer)
}

#[test]
fn a_restarted_access_choice_checks_the_assignment() {
    restored_access_choice(true);
}

#[test]
fn a_valid_restored_access_choice_starts_once() {
    restored_access_choice(false);
}

fn restored_access_choice(revoke: bool) {
    let (plan, middle, answer) = waiting_for_access();
    let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
        serve_fleet(HarnessKind::ClaudeCode, store, harness, fulcrum, dir, log)
    });
    assert_eq!(
        plan.working
            .pair
            .count("requests WHERE state='waiting' AND kind='choose-access'"),
        1
    );
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    let chosen = person(&mut plan.working.pair, &answer);
    assert_eq!(chosen["reply"], "ok", "{chosen}");
    if revoke {
        clear_project(&plan);
    }
    open_on(&mut plan.working, &middle, &middle, "ask-first", MODEL);
    assert_eq!(plan.working.prompt_in(&middle, 2).is_some(), !revoke);
    assert_eq!(
        plan.working.turn_state(&middle, 2),
        if revoke { "failed" } else { "working" }
    );
    assert_eq!(follow_up_prompts(&plan, &middle), usize::from(!revoke));
}

enum AccessReport {
    None,
    Running,
    Ended,
}

fn resume_access_choice(report: AccessReport) {
    let (mut plan, middle, answer) = waiting_for_access();
    let end_report = || HarnessEvent::OwnTurnFinished {
        thread_id: middle.clone(),
        outcome: TurnOutcome::Done,
    };
    if !matches!(report, AccessReport::None) {
        let pair = &mut plan.working.pair;
        pair.harness.report_own_turns();
        pair.harness.push_events([
            HarnessEvent::OwnTurnBegan {
                thread_id: middle.clone(),
                message: String::new(),
                source: crowbar_lever::harness::OwnTurnSource::Report {
                    turn: 1,
                    reference: "report-1".into(),
                },
            },
            HarnessEvent::TextChunk {
                thread_id: middle.clone(),
                text: "Report.".into(),
            },
        ]);
        if matches!(report, AccessReport::Ended) {
            pair.harness.push_event(end_report());
        }
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(
            plan.working.turn_state(&middle, 3),
            if matches!(report, AccessReport::Ended) {
                "done"
            } else {
                "working"
            }
        );
        assert_eq!(plan.working.turn_state(&middle, 2), "working");
    }
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    let chosen = person(&mut plan.working.pair, &answer);
    assert_eq!(chosen["reply"], "ok", "{chosen}");
    if matches!(report, AccessReport::Running) {
        assert_eq!(follow_up_prompts(&plan, &middle), 0);
        plan.working.pair.harness.push_event(end_report());
        plan.rest();
    }
    plan.working.pair.harness.push_event(HarnessEvent::ModeSet {
        thread_id: middle.clone(),
        turn: Some(2),
    });
    plan.working.prompt_in(&middle, 2).unwrap();
    assert_eq!(follow_up_prompts(&plan, &middle), 1);
}

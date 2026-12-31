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

fn restore_project(plan: &Plan, project: &str) {
    plan.working
        .pair
        .db
        .execute(
            "UPDATE threads SET project_id=?2 WHERE id=?1",
            [&plan.working.parent, project],
        )
        .unwrap();
}

pub(super) fn verify_project(plan: &mut Plan, answer: &Value) {
    change(plan, "pause-group");
    assert_eq!(person(&mut plan.working.pair, answer)["code"], "refused");
    let project = clear_project(plan);
    let denied = control(plan, "resume-group");
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(person(&mut plan.working.pair, answer)["code"], "refused");
    assert_eq!(approvals(plan), 0);
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    restore_project(plan, &project);
    change(plan, "resume-group");
    assert_eq!(person(&mut plan.working.pair, answer)["reply"], "ok");
    assert_eq!(approvals(plan), 1);
}

#[test]
fn a_carried_report_checks_the_original_project_on_resume() {
    let (mut plan, middle, child) = nested_group();
    plan.working.finishes(&middle, 1);
    plan.working.finishes(&child, 1);
    plan.working.prompt_in(&middle, 2).unwrap();
    assert_eq!(plan.row(0)["child"]["turn"], 2);
    let answer = ask(&mut plan, 0);
    verify_project(&mut plan, &answer);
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
fn a_recovered_assignment_checks_the_original_project_on_resume() {
    let (mut plan, _, answer) = recovered_request();
    verify_project(&mut plan, &answer);
}

#[test]
fn a_recovered_read_only_request_can_be_resumed_after_the_prompt_ends() {
    let (mut plan, child, answer) = recovered_request();
    plan.working.finishes(&child, 2);
    verify_project(&mut plan, &answer);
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
    verify_project(plan, &answer);
}

#[test]
fn a_follow_up_request_cannot_be_released_under_a_different_project() {
    let (mut plan, middle, _) = nested_group();
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    verify_follow_up_request(&mut plan, &middle);
}

#[test]
fn group_pause_holds_even_a_permission_covered_by_the_current_mode() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.harness.cover_requests_in(FULL);
    pair.harness.push_event(permission(&child, 75));
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(approvals(&plan), 1);
    change(&mut plan, "pause-group");
    let pair = &mut plan.working.pair;
    pair.harness.push_event(permission(&child, 76));
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(approvals(&plan), 1);
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", &child);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    let project = clear_project(&plan);
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    restore_project(&plan, &project);
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 1);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 2);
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
fn group_pause_keeps_the_later_turns_automatic_permission() {
    let (mut plan, child) = activity::personal_turn_beside_command();
    plan.working.pair.harness.cover_requests_in(FULL);
    for expected in 1..=2 {
        if expected == 2 {
            change(&mut plan, "pause-group");
        }
        let pair = &mut plan.working.pair;
        pair.harness.push_event(permission(&child, 78 + expected as u64));
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(approvals(&plan), expected);
    }
}

#[test]
fn group_pause_keeps_the_later_turns_share_answerable() {
    let (mut plan, child) = activity::personal_turn_beside_command();
    let request = open_share(&mut plan, &child);
    change(&mut plan, "pause-group");
    let answer = json!({"op":"answer-share","thread":child,"request":request,"answer":"no"});
    let reply = by_person(&mut plan.working.pair, &answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn group_pause_keeps_the_later_turns_private_request_answerable() {
    let (mut plan, child) = activity::personal_turn_beside_command();
    let card = private_input::deferred_input(&mut plan, &child);
    change(&mut plan, "pause-group");
    let answer = json!({"op":"answer-secret","thread":child,"request":card["request"],"values":null});
    let reply = by_person(&mut plan.working.pair, &answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn group_pause_distinguishes_a_withdrawn_share_from_a_waiting_one() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    change(&mut plan, "pause-group");
    let request = open_share(&mut plan, &child);
    let answer = json!({"op":"answer-share","thread":child,"request":request,"answer":"no"});
    let pair = &mut plan.working.pair;
    assert_eq!(by_person(pair, &answer)["code"], "refused");
    pair.service.on_peer_gone(TOOL);
    assert_eq!(by_person(pair, &answer)["code"], "no-request");
    assert_eq!(plan.row(0)["pause"]["state"], "unsupported");
}

#[test]
fn a_share_before_the_next_wake_keeps_a_revoked_group_paused() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    change(&mut plan, "pause-group");
    let project = clear_project(&plan);
    open_share(&mut plan, &child);
    let denied = control(&mut plan, "resume-group");
    assert_eq!(denied["code"], "refused", "{denied}");
    restore_project(&plan, &project);
    change(&mut plan, "resume-group");
}

#[test]
fn a_share_while_a_siblings_resume_is_pending_keeps_both_paused() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    plan.open(0);
    let child = plan.child(1).unwrap();
    plan.working.opens(&child, 1, MODEL);
    let answer = ask(&mut plan, 0);
    change(&mut plan, "pause-group");
    let frame = json!({"op":"resume-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let pair = &mut plan.working.pair;
    let pending = pair.service.handle_request(123, true, false, &frame, &mut pair.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    crate::service_in_process::copies::wait_for_copy_step(&pair.service);
    open_share(&mut plan, &child);
    let pair = &mut plan.working.pair;
    let denied = project_reply(&mut pair.service, &mut pair.log, 123);
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(person(pair, &answer)["code"], "refused");
    change(&mut plan, "resume-group");
}

#[test]
fn stopping_a_paused_parent_updates_even_a_finished_nested_row() {
    use crowbar_protocol::lever::TaskSummary;

    let (mut plan, middle, child) = nested_group();
    plan.working.done(&child, 1);
    change(&mut plan, "pause-group");
    let held = plan.working.row_of(&middle, &child);
    assert_eq!(held["pause"]["inherited"], true, "{held}");
    let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let pair = &mut plan.working.pair;
    let mut events = pair
        .service
        .handle_request(PERSON, true, false, &stop, &mut pair.log)
        .broadcasts;
    events.extend(pair.service.on_wake(&mut pair.log).broadcasts);
    assert_eq!(pair.count("meta WHERE key GLOB 'task_pause:*'"), 0);
    let released = plan.working.row_of(&middle, &child);
    assert_eq!(
        released["pause"],
        json!({"revision":2,"state":"released"}),
        "{released}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.thread_id == middle && e.message["task"] == released)
    );
    let row: TaskSummary = serde_json::from_value(released).unwrap();
    assert!(row.supersedes(&serde_json::from_value(held).unwrap()));
}

#[test]
fn a_result_read_cannot_close_a_paused_group() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    change(&mut plan, "pause-group");
    plan.ends(0, "Checked.", TurnOutcome::Done);
    let task = plan.ids[0].clone();
    let result = plan.call("task_result", json!({"task":task}));
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    change(&mut plan, "resume-group");
    assert_eq!(plan.call("task_result", json!({"task":task}))["ok"], true);
}

#[test]
fn a_result_read_cannot_fail_a_paused_dependent() {
    let mut plan = limited(&[step("fake", "Find", &[]), step("fake", "Check", &[1])]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    change(&mut plan, "pause-group");
    plan.working.breaks_off(&child, 1);
    let task = plan.ids[0].clone();
    let result = plan.call("task_result", json!({"task":task}));
    assert_eq!(plan.row(1)["state"], "starting", "{result}");
    assert_eq!(result["ok"], false, "{result}");
    change(&mut plan, "resume-group");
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
fn a_follow_up_waiting_for_access_cannot_start_while_paused() {
    let (mut plan, middle) = follow_up_waiting_for_mode("ask-first");
    change(&mut plan, "pause-group");
    plan.working.pair.harness.push_event(HarnessEvent::ModeSet {
        thread_id: middle.clone(),
        turn: Some(2),
    });
    plan.rest();
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    assert_ne!(plan.working.pair.service.poll_timeout_ms(), 0);
    change(&mut plan, "resume-group");
    plan.working.prompt_in(&middle, 2).unwrap();
    assert_eq!(follow_up_prompts(&plan, &middle), 1);
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "unsupported");
}

#[test]
fn group_pause_preserves_an_earlier_helpers_request_during_a_more_restricted_follow_up() {
    resume_helper_with_less_access(false);
}

#[test]
fn group_pause_preserves_an_earlier_helpers_request_after_a_more_restricted_follow_up() {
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
    change(&mut plan, "pause-group");
    let project = clear_project(&plan);
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    restore_project(&plan, &project);
    change(&mut plan, "resume-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
    assert_eq!(
        plan.working.text("SELECT mode FROM threads WHERE id=?1", &middle),
        "ask-first"
    );
}

#[test]
fn group_pause_releases_a_persons_held_follow_up_on_promotion() {
    promote_held_follow_up(false);
}

#[test]
fn group_pause_releases_an_already_prepared_follow_up_on_promotion() {
    promote_held_follow_up(true);
}

fn promote_held_follow_up(ready: bool) {
    let (mut plan, middle) = follow_up_waiting_for_mode("ask-first");
    change(&mut plan, "pause-group");
    if ready {
        plan.working.pair.harness.push_event(HarnessEvent::ModeSet {
            thread_id: middle.clone(),
            turn: Some(2),
        });
        plan.rest();
    }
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
fn group_pause_keeps_a_queued_follow_up_until_the_same_project_can_send_it() {
    queued_follow_up(false, true);
}

#[test]
fn group_pause_rechecks_a_queued_follow_up_before_sending() {
    queued_follow_up(true, true);
}

#[test]
fn group_pause_does_not_lose_a_queued_message_when_the_assignment_finishes() {
    queued_follow_up(false, false);
}

#[test]
fn group_pause_checks_a_queued_messages_project_even_when_the_assignment_finishes() {
    queued_follow_up(true, false);
}

fn paused_queue(nested: bool) -> (Plan, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    if nested {
        plan.working.child_of(&middle, "index", &assign("fake"));
    }
    plan.working.pair.harness.set_decline_steer(true);
    let follow_up = json!({"op":"send","thread":middle,"text":"Check the summary."});
    let queued = person(&mut plan.working.pair, &follow_up);
    assert_eq!(queued["reply"], "queued", "{queued}");
    change(&mut plan, "pause-group");
    plan.working.finishes(&middle, 1);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    (plan, middle)
}

#[test]
fn group_pause_keeps_an_unsent_message_attached_across_restart() {
    let (plan, middle) = paused_queue(false);
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    assert_eq!(plan.row(0)["state"], "working");
    change(&mut plan, "resume-group");
    open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(follow_up_prompts(&plan, &middle), 1);
}

#[test]
fn group_pause_keeps_a_queued_message_when_the_harness_is_missing_at_restart() {
    let (plan, middle) = paused_queue(false);
    let mut offline = without_harness(plan);
    offline.rest();
    assert_eq!(offline.row(0)["state"], "working");
    let mut plan = waiting::again(offline);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    change(&mut plan, "resume-group");
    open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(follow_up_prompts(&plan, &middle), 1);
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
fn group_pause_releases_a_project_place_if_the_harness_is_absent_at_resume() {
    let (plan, _) = paused_queue(false);
    let mut plan = without_harness(plan);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "working");
    change(&mut plan, "resume-group");
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_leaves_no_queued_message_after_the_person_stops_the_group() {
    let (mut plan, middle) = paused_queue(false);
    change(&mut plan, "stop-group");
    plan.rest();
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
}

fn queued_follow_up(revoke: bool, nested: bool) {
    let (mut plan, middle) = paused_queue(nested);
    if revoke {
        clear_project(&plan);
    }
    change(&mut plan, "resume-group");
    assert_eq!(plan.working.prompt_in(&middle, 2).is_some(), !revoke);
    assert_eq!(follow_up_prompts(&plan, &middle), usize::from(!revoke));
}

#[test]
fn a_held_follow_up_checks_the_original_project_again_before_sending() {
    let (mut plan, middle) = follow_up_waiting_for_mode("ask-first");
    change(&mut plan, "pause-group");
    clear_project(&plan);
    change(&mut plan, "resume-group");
    plan.working.pair.harness.push_event(HarnessEvent::ModeSet {
        thread_id: middle.clone(),
        turn: Some(2),
    });
    assert!(plan.working.prompt_in(&middle, 2).is_none());
    assert_eq!(plan.working.turn_state(&middle, 2), "failed");
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
}

#[test]
fn a_follow_up_that_uses_less_access_can_resume_its_own_request() {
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
fn group_pause_resumes_the_original_access_choice_after_a_harness_report() {
    resume_access_choice(AccessReport::Ended);
}

#[test]
fn group_pause_resumes_a_pending_access_choice_during_a_harness_report() {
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
fn group_pause_checks_the_assignment_after_a_restarted_access_choice() {
    restored_access_choice(true);
}

#[test]
fn group_pause_resumes_a_valid_restored_access_choice_once() {
    restored_access_choice(false);
}

fn restored_access_choice(revoke: bool) {
    let (mut plan, middle, answer) = waiting_for_access();
    change(&mut plan, "pause-group");
    let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
        serve_fleet(HarnessKind::ClaudeCode, store, harness, fulcrum, dir, log)
    });
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    change(&mut plan, "resume-group");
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
    change(&mut plan, "pause-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    let project = clear_project(&plan);
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
    restore_project(&plan, &project);
    change(&mut plan, "resume-group");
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

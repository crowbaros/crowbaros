use super::*;
use crate::claude::PendingControl;
use crate::harness::TurnOutcome;

fn original_report(h: &mut ClaudeHarness, begin: Value) {
    let events = heard(h, begin);
    assert!(
        matches!(events.as_slice(), [
        HarnessEvent::OwnTurnBegan { source: OwnTurnSource::Report { turn: 7, reference }, .. }
    ] if !reference.is_empty()),
        "{events:?}"
    );
    assert!(h.reporting_request().is_none());
    for event in calling("late-read", "late") {
        heard(h, event);
    }
    assert!(!claim(h, "late-read"));
}

#[test]
fn goal_ordering_an_acknowledged_withdrawal_keeps_the_other_reports_submission() {
    for control_first in [false, true] {
        let mut h = waiting();
        let [notification, submit, begin] = report("draft", "run", "bash", "late");
        heard(&mut h, notification);
        let uuid = send(&mut h, 8);
        h.begin_background_request(BackgroundRequest {
            turn: 8,
            mode: "ask-first".into(),
            cwd: "/project".into(),
            revision: 1,
        });
        assert!(heard(&mut h, submit).is_empty());
        h.revoke_background_request(Some(8));
        h.cancel_prompt("s", Some(8));
        h.pending_controls
            .insert("withdraw".into(), PendingControl::CancelPrompt { uuid: uuid.clone() });
        let control = json!({"type":"control_response","response":{"subtype":"success","request_id":"withdraw",
            "response":{"cancelled":true,"message_uuid":uuid}}});
        let acknowledgement = lifecycle(&uuid, "cancelled");
        let order = if control_first {
            [control, acknowledgement]
        } else {
            [acknowledgement, control]
        };
        let mut events = Vec::new();
        for event in order {
            events.extend(heard(&mut h, event));
        }
        assert!(
            matches!(
                events.as_slice(),
                [HarnessEvent::PromptFinished {
                    turn: 8,
                    outcome: TurnOutcome::Stopped,
                    ..
                }]
            ),
            "{events:?}"
        );
        original_report(&mut h, begin);
    }
}

#[test]
fn goal_ordering_two_completions_can_join_one_report_while_a_different_prompt_is_withdrawn() {
    for acknowledged in [false, true] {
        let mut h = waiting_for_two();
        let [first, submit, begin] = report("draft", "run", "bash", "late");
        heard(&mut h, first);
        let uuid = send(&mut h, 8);
        assert!(heard(&mut h, submit).is_empty());
        h.revoke_background_request(Some(8));
        h.cancel_prompt("s", Some(8));
        let acknowledge = |h: &mut ClaudeHarness| {
            let ended = heard(h, lifecycle(&uuid, "cancelled"));
            assert!(
                matches!(
                    ended.as_slice(),
                    [HarnessEvent::PromptFinished {
                        turn: 8,
                        outcome: TurnOutcome::Stopped,
                        ..
                    }]
                ),
                "{ended:?}"
            );
        };
        if acknowledged {
            acknowledge(&mut h);
        }
        let [second, joined, _] = report("map", "second", "check", "late");
        heard(&mut h, second);
        assert!(heard(&mut h, joined).is_empty());
        original_report(&mut h, begin);
        if !acknowledged {
            acknowledge(&mut h);
        }
    }
}

#[test]
fn goal_ordering_interruption_before_registration_keeps_only_the_original_launch() {
    for agent in [false, true] {
        for after_result in [false, true] {
            let (mut h, command) = person();
            let [tool, start] = launch(agent, "draft", "run", "bash");
            heard(&mut h, tool);
            h.revoke_background_request(Some(7));
            h.cancel_prompt("s", Some(7));
            let [_, result] = finish(&command, json!([]));
            let order = if after_result { [result, start] } else { [start, result] };
            for event in order {
                heard(&mut h, event);
            }
            another_turn(&mut h);
            let [notification, submit, begin] = report("draft", "run", "bash", "late");
            heard(&mut h, notification);
            heard(&mut h, submit);
            original_report(&mut h, begin);
        }
    }
}

#[test]
fn goal_shutdown_a_tool_observed_during_cancellation_keeps_only_its_original_owner() {
    for agent in [false, true] {
        let (mut h, command) = person();
        let [tool, start] = launch(agent, "draft", "run", "bash");
        let [call, callback] = calling("read", "first");
        heard(&mut h, call);
        h.revoke_background_request(Some(7));
        h.cancel_prompt("s", Some(7));
        heard(&mut h, callback);
        assert!(!claim(&mut h, "read"));
        heard(&mut h, tool);
        heard(&mut h, finish(&command, json!([]))[1].clone());
        let [stray, unowned] = launch(true, "stray", "unknown", "outside");
        heard(&mut h, stray);
        heard(&mut h, unowned);
        assert_eq!(h.retired_turn_of("stray"), None);
        let uuid = send(&mut h, 8);
        heard(&mut h, lifecycle(&uuid, "started"));
        heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "other"));
        let mut next = init();
        next["user_message_uuids"] = json!([uuid]);
        heard(&mut h, next);
        heard(&mut h, start);
        if agent {
            assert_eq!(h.retired_turn_of("draft"), Some(7));
        }
        heard(&mut h, finish(&uuid, json!([]))[1].clone());
        let [notification, submit, begin] = report("draft", "run", "bash", "late");
        heard(&mut h, notification);
        heard(&mut h, submit);
        original_report(&mut h, begin);
    }
}

#[test]
fn goal_ordering_late_registration_does_not_take_a_newer_prompts_access() {
    let (mut h, command) = person();
    let [tool, start] = launch(false, "draft", "run", "bash");
    heard(&mut h, tool);
    h.cancel_prompt("s", Some(7));
    heard(&mut h, finish(&command, json!([]))[1].clone());
    let uuid = send(&mut h, 8);
    h.begin_background_request(BackgroundRequest {
        turn: 8,
        mode: "ask-first".into(),
        cwd: "/project".into(),
        revision: 1,
    });
    heard(&mut h, lifecycle(&uuid, "started"));
    heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "other"));
    let mut next = init();
    next["user_message_uuids"] = json!([uuid]);
    heard(&mut h, next);
    heard(&mut h, start);
    let [mut stop, result] = finish(&uuid, json!([{"id":"draft","type":"shell","status":"running"}]));
    stop["request"]["input"]["prompt_id"] = json!("other");
    heard(&mut h, stop);
    heard(&mut h, result);
    let [notification, submit, begin] = report("draft", "run", "bash", "late");
    heard(&mut h, notification);
    heard(&mut h, submit);
    original_report(&mut h, begin);
}

#[test]
fn goal_ordering_a_new_session_or_retired_call_cannot_match_an_earlier_launch() {
    for replaced in [false, true] {
        let (mut h, command) = person();
        let [tool, start] = launch(false, "draft", "run", "bash");
        heard(&mut h, tool);
        h.cancel_prompt("s", Some(7));
        heard(&mut h, finish(&command, json!([]))[1].clone());
        if replaced {
            h.caller.initialize("s", true, Some("2.1.358"));
        } else {
            heard(
                &mut h,
                json!({"type":"user","session_id":"s","message":{"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"bash","content":"Finished"}
                ]}}),
            );
        }
        heard(&mut h, start);
        let [notification, submit, begin] = report("draft", "run", "bash", "late");
        heard(&mut h, notification);
        heard(&mut h, submit);
        let events = heard(&mut h, begin);
        assert!(
            matches!(
                events.as_slice(),
                [HarnessEvent::OwnTurnBegan {
                    source: OwnTurnSource::Callback,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert!(h.reporting_request().is_none());
    }
}

fn queue_steer(h: &mut ClaudeHarness) -> String {
    h.session_to_thread.insert("s".into(), "t".into());
    assert!(h.can_steer("s"));
    h.steer("t", 1, "s", None, Default::default(), "An assignment finished.");
    h.pending_steers[0].uuid.clone()
}

fn steering() -> (ClaudeHarness, String, String) {
    let (mut h, command) = person();
    let uuid = queue_steer(&mut h);
    (h, command, uuid)
}

fn result_without_prompt_start() -> (ClaudeHarness, String) {
    let (mut h, command) = sending();
    let uuid = queue_steer(&mut h);
    let mut begin = init();
    begin["user_message_uuids"] = json!([command]);
    assert!(heard(&mut h, begin).is_empty());
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    (h, uuid)
}

fn accept_steer(h: &mut ClaudeHarness, event: Value) {
    let events = heard(h, event);
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::SteerAnswered {
                steer: 1,
                taken: Ok(())
            }]
        ),
        "{events:?}"
    );
}

fn start_steer(h: &mut ClaudeHarness, uuid: &str) {
    accept_steer(h, lifecycle(uuid, "started"));
}

fn steering_result(h: &mut ClaudeHarness, uuid: &str, expected: TurnOutcome) {
    end_steer(h, finish(uuid, json!([]))[1].clone(), expected);
}

fn end_steer(h: &mut ClaudeHarness, result: Value, expected: TurnOutcome) {
    let events = heard(h, result);
    let [HarnessEvent::PromptFinished { turn: 7, outcome, .. }] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(*outcome, expected);
}

fn reply_to_steer(h: &mut ClaudeHarness, uuid: &str) {
    heard(h, hook("lever-prompt", "UserPromptSubmit", "late"));
    let mut start = init();
    start["user_message_uuids"] = json!([uuid]);
    assert!(heard(h, start).is_empty());
    let text = heard(h, crate::claude::tests::spoken());
    assert!(matches!(text.as_slice(), [HarnessEvent::TextChunk { .. }]), "{text:?}");
    for event in calling("late-call", "late") {
        heard(h, event);
    }
    assert!(!claim(h, "late-call"));
}

fn next_prompt(h: &mut ClaudeHarness) {
    let command = send(h, 8);
    let next = heard(h, lifecycle(&command, "started"));
    assert!(matches!(
        next.as_slice(),
        [HarnessEvent::PromptAccepted { turn: 8, .. }]
    ));
    assert!(h.can_steer("s"));
    let ended = heard(h, finish(&command, json!([]))[1].clone());
    assert!(
        matches!(
            ended.as_slice(),
            [HarnessEvent::PromptFinished {
                turn: 8,
                outcome: TurnOutcome::Done,
                ..
            }]
        ),
        "{ended:?}"
    );
}

#[test]
fn a_steer_started_after_the_result_keeps_its_reply_with_the_same_turn() {
    let (mut h, command, uuid) = steering();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    for (mut h, uuid) in [(h, uuid), result_without_prompt_start()] {
        start_steer(&mut h, &uuid);
        reply_to_steer(&mut h, &uuid);
        steering_result(&mut h, &uuid, TurnOutcome::Done);
        next_prompt(&mut h);
    }
}

#[test]
fn stop_reaches_a_late_steer_even_when_the_prompt_had_no_start_event() {
    let (mut h, uuid) = result_without_prompt_start();
    h.cancel_prompt("s", Some(7));
    start_steer(&mut h, &uuid);
    assert!(h.stop_requested);
    steering_result(&mut h, &uuid, TurnOutcome::Stopped);
    assert!(!h.stop_requested);
}

#[test]
fn a_refused_prompt_finishes_as_soon_as_its_steer_is_cancelled() {
    let (mut h, command) = sending();
    let uuid = queue_steer(&mut h);
    assert!(heard(&mut h, lifecycle(&command, "refused")).is_empty());
    let mut cancelled = lifecycle(&uuid, "cancelled");
    cancelled.as_object_mut().unwrap().remove("session_id");
    let events = heard(&mut h, cancelled);
    let [
        HarnessEvent::SteerAnswered {
            steer: 1,
            taken: Err(_),
        },
        HarnessEvent::PromptFinished {
            turn: 7,
            outcome: TurnOutcome::Failed(failure),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert!(failure.prompt_refused);
}

#[test]
fn a_steer_accepted_after_a_refusal_keeps_the_original_failure() {
    for state in ["refused", "discarded", "cancelled"] {
        let (mut h, command) = sending();
        let uuid = queue_steer(&mut h);
        assert!(heard(&mut h, lifecycle(&command, state)).is_empty());
        start_steer(&mut h, &uuid);
        assert!(!h.can_steer("s"));
        reply_to_steer(&mut h, &uuid);
        let failure = crate::harness::Failure::from("Full.".to_owned()).refused_prompt();
        steering_result(&mut h, &uuid, TurnOutcome::Failed(failure));
        next_prompt(&mut h);
    }
}

#[test]
fn stopping_a_cancelled_prompt_interrupts_its_late_steer() {
    for before in [true, false] {
        let (mut h, command) = sending();
        let uuid = queue_steer(&mut h);
        if before {
            h.cancel_prompt("s", Some(7));
        }
        assert!(heard(&mut h, lifecycle(&command, "cancelled")).is_empty());
        if !before {
            h.cancel_prompt("s", Some(7));
        }
        start_steer(&mut h, &uuid);
        assert!(h.stop_requested);
        steering_result(&mut h, &uuid, TurnOutcome::Stopped);
        assert!(!h.stop_requested);
        next_prompt(&mut h);
    }
}

fn user_steer(uuid: &str) -> Value {
    json!({"type":"user","session_id":"s","uuid":uuid,
        "message":{"role":"user","content":"An assignment finished."}})
}

#[test]
fn only_the_main_session_can_answer_a_pending_steer() {
    let (mut h, command, uuid) = steering();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    for event in [
        lifecycle(&uuid, "started"),
        user_steer(&uuid),
        lifecycle(&uuid, "cancelled"),
    ] {
        for (key, value) in [
            ("session_id", json!("other")),
            ("parent_tool_use_id", json!("child")),
            ("isReplay", json!(true)),
        ] {
            let mut unrelated = event.clone();
            unrelated[key] = value;
            assert!(heard(&mut h, unrelated).is_empty(), "{key}: {event}");
        }
        if event["state"] != "cancelled" {
            let mut missing = event;
            missing.as_object_mut().unwrap().remove("session_id");
            assert!(heard(&mut h, missing).is_empty());
        }
    }
    start_steer(&mut h, &uuid);
    steering_result(&mut h, &uuid, TurnOutcome::Done);
}

#[test]
fn a_live_user_message_can_acknowledge_a_late_steer_exactly_once() {
    for flag in [None, Some("isReplay"), Some("is_replay")] {
        for lifecycle_follows in [false, true] {
            let (mut h, command, uuid) = steering();
            assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
            let mut user = user_steer(&uuid);
            if let Some(flag) = flag {
                user[flag] = json!(true);
                assert!(heard(&mut h, user.clone()).is_empty());
                user[flag] = json!(false);
            }
            accept_steer(&mut h, user);
            if lifecycle_follows {
                assert!(heard(&mut h, lifecycle(&uuid, "started")).is_empty());
            }
            reply_to_steer(&mut h, &uuid);
            steering_result(&mut h, &uuid, TurnOutcome::Done);
            next_prompt(&mut h);
        }
    }
}

#[test]
fn a_late_steer_on_a_failed_turn_cannot_answer_the_next_prompt() {
    for stop in [false, true] {
        let (mut h, command, uuid) = steering();
        let mut result = finish(&command, json!([]))[1].clone();
        result["is_error"] = json!(true);
        result["errors"] = json!(["Original failure."]);
        assert!(heard(&mut h, result).is_empty());
        start_steer(&mut h, &uuid);
        reply_to_steer(&mut h, &uuid);
        assert!(!h.can_steer("s"));
        if stop {
            h.cancel_prompt("s", Some(7));
            steering_result(&mut h, &uuid, TurnOutcome::Stopped);
        } else {
            steering_result(
                &mut h,
                &uuid,
                TurnOutcome::Failed("Original failure.".to_owned().into()),
            );
        }
        next_prompt(&mut h);
    }
}

#[test]
fn a_steer_taken_during_the_turn_needs_only_one_result() {
    let (mut h, command, uuid) = steering();
    start_steer(&mut h, &uuid);
    steering_result(&mut h, &command, TurnOutcome::Done);
}

#[test]
fn a_stop_while_the_result_waits_for_a_steer_applies_only_to_that_turn() {
    for (when, stops) in [("prompt", true), ("session", true), ("before", true), ("other", false)] {
        let (mut h, command, uuid) = steering();
        if when == "before" {
            h.cancel_prompt("s", Some(7));
        }
        assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
        match when {
            "prompt" => h.cancel_prompt("s", Some(7)),
            "session" => h.cancel_session("s"),
            "other" => h.cancel_prompt("s", Some(6)),
            _ => {}
        }
        start_steer(&mut h, &uuid);
        assert_eq!(h.stop_requested, stops, "{when}");
        steering_result(
            &mut h,
            &uuid,
            if stops { TurnOutcome::Stopped } else { TurnOutcome::Done },
        );
        assert!(!h.stop_requested);
    }
}

#[test]
fn a_cancelled_steer_releases_the_stopped_turn_without_another_result() {
    let (mut h, command, uuid) = steering();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    h.cancel_prompt("s", Some(7));
    let events = heard(&mut h, lifecycle(&uuid, "cancelled"));
    let [
        HarnessEvent::SteerAnswered { taken: Err(_), .. },
        HarnessEvent::PromptFinished { turn: 7, outcome, .. },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(*outcome, TurnOutcome::Stopped);
    assert!(!h.stop_requested);
}

fn until_exit(h: &mut ClaudeHarness) -> Vec<HarnessEvent> {
    use std::time::{Duration, Instant};
    let env = crate::claude::transport::SpawnEnv {
        clear: true,
        set: &[],
        remove: &[],
    };
    let args = ["-c".into(), "exit 0".into()];
    h.transport =
        Some(crate::claude::ClaudeTransport::spawn("Claude", "/bin/sh", &args, env, None, None, None).unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    loop {
        events.extend(h.on_readable());
        if matches!(events.last(), Some(HarnessEvent::Exited)) {
            return events;
        }
        assert!(Instant::now() < deadline, "{events:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn exit_during_a_late_steer_keeps_the_original_failure_unless_stopped() {
    for stop in ["never", "before", "during"] {
        let (mut h, command, uuid) = steering();
        let mut result = finish(&command, json!([]))[1].clone();
        result["is_error"] = json!(true);
        result["errors"] = json!(["Original failure."]);
        assert!(heard(&mut h, result).is_empty());
        if stop == "before" {
            h.cancel_prompt("s", Some(7));
        }
        start_steer(&mut h, &uuid);
        if stop == "during" {
            h.cancel_prompt("s", Some(7));
        }
        let events = until_exit(&mut h);
        let [
            HarnessEvent::PromptFinished { turn: 7, outcome, .. },
            HarnessEvent::Exited,
        ] = events.as_slice()
        else {
            panic!("{stop}: {events:?}");
        };
        let expected = if stop == "never" {
            TurnOutcome::Failed("Original failure.".to_owned().into())
        } else {
            TurnOutcome::Stopped
        };
        assert_eq!(*outcome, expected);
        assert!(
            !h.on_readable()
                .iter()
                .any(|e| matches!(e, HarnessEvent::PromptFinished { .. }))
        );
    }
}

#[test]
fn a_late_steer_can_initialize_before_either_acknowledgement_without_losing_stop() {
    for echo in [false, true] {
        for stop in ["never", "before", "after"] {
            let (mut h, command, uuid) = steering();
            assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
            if stop == "before" {
                h.cancel_prompt("s", Some(7));
            }
            let mut begin = init();
            if echo {
                begin["user_message_uuid"] = json!(uuid);
            } else {
                begin["user_message_uuids"] = json!([uuid]);
            }
            for (key, value) in [
                ("session_id", json!("other")),
                ("parent_tool_use_id", json!("child")),
                ("isReplay", json!(true)),
            ] {
                let mut other = begin.clone();
                other[key] = value;
                assert!(heard(&mut h, other).is_empty());
                assert!(heard(&mut h, crate::claude::tests::spoken()).is_empty());
            }
            accept_steer(&mut h, begin);
            if stop == "after" {
                h.cancel_prompt("s", Some(7));
            }
            if stop == "never" {
                let text = heard(&mut h, crate::claude::tests::spoken());
                assert!(matches!(text.as_slice(), [HarnessEvent::TextChunk { .. }]), "{text:?}");
            }
            let accepted = if echo {
                user_steer(&uuid)
            } else {
                lifecycle(&uuid, "started")
            };
            assert!(heard(&mut h, accepted).is_empty());
            assert_eq!(h.stop_requested, stop != "never");
            let outcome = if stop == "never" {
                TurnOutcome::Done
            } else {
                TurnOutcome::Stopped
            };
            steering_result(&mut h, &uuid, outcome);
            next_prompt(&mut h);
        }
    }
}

#[test]
fn only_a_result_for_the_late_steer_can_release_its_turn() {
    for ids in ["scalar", "array", "none", "bare"] {
        let (mut h, command, uuid) = steering();
        assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
        start_steer(&mut h, &uuid);
        for (key, value) in [
            ("session_id", json!("other")),
            ("parent_tool_use_id", json!("child")),
            ("is_replay", json!(true)),
            ("origin", json!({"kind":"task-notification"})),
            ("user_message_uuid", json!(command)),
            ("user_message_uuids", json!([command])),
            ("user_message_uuids", json!([uuid, command])),
        ] {
            let mut unrelated = finish(&uuid, json!([]))[1].clone();
            unrelated[key] = value;
            let events = heard(&mut h, unrelated);
            assert!(events.is_empty(), "{key}: {events:?}");
        }
        reply_to_steer(&mut h, &uuid);
        let mut result = json!({"type":"result","subtype":"success","session_id":"s"});
        match ids {
            "scalar" => result["user_message_uuid"] = json!(uuid),
            "array" => result["user_message_uuids"] = json!([uuid]),
            "bare" => result = json!({"type":"result","subtype":"success"}),
            _ => {}
        }
        end_steer(&mut h, result, TurnOutcome::Done);
        next_prompt(&mut h);
    }
}

#[test]
fn stop_for_another_session_cannot_interrupt_a_late_steer() {
    for whole_thread in [true, false] {
        let (mut h, command, uuid) = steering();
        assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
        let stop = |h: &mut ClaudeHarness| {
            if whole_thread {
                h.cancel_session("other");
            } else {
                h.cancel_prompt("other", Some(7));
            }
            assert!(!h.stop_requested);
        };
        stop(&mut h);
        start_steer(&mut h, &uuid);
        assert!(!h.stop_requested);
        stop(&mut h);
        steering_result(&mut h, &uuid, TurnOutcome::Done);
    }
}

fn cleared(mut event: Value) -> Value {
    event["session_id"] = json!("after-clear");
    event
}

fn prompt_after_clear() -> (ClaudeHarness, String) {
    let mut h = idle_claude();
    h.session_initialized = true;
    h.send_prompt("t", 6, "s", None, Default::default(), "/clear");
    let clear = h.prompt_uuid.clone().unwrap();
    heard(&mut h, lifecycle(&clear, "started"));
    let mut begin = cleared(init());
    begin["user_message_uuids"] = json!([clear]);
    heard(&mut h, begin);
    heard(&mut h, cleared(finish(&clear, json!([]))[1].clone()));
    let command = send(&mut h, 7);
    heard(&mut h, cleared(lifecycle(&command, "started")));
    (h, command)
}

fn after_clear() -> (ClaudeHarness, String, String) {
    let (mut h, command) = prompt_after_clear();
    let uuid = queue_steer(&mut h);
    (h, command, uuid)
}

#[test]
fn a_steer_after_clear_follows_only_the_main_session_until_the_process_is_reset() {
    let (mut h, command, uuid) = after_clear();
    for (key, value) in [
        ("parent_tool_use_id", json!("child")),
        ("isReplay", json!(true)),
        ("session_id", json!("")),
    ] {
        let mut other = init();
        other[key] = value;
        assert!(heard(&mut h, other).is_empty());
    }
    assert!(heard(&mut h, lifecycle(&uuid, "started")).is_empty());
    accept_steer(&mut h, cleared(lifecycle(&uuid, "started")));
    end_steer(
        &mut h,
        cleared(finish(&command, json!([]))[1].clone()),
        TurnOutcome::Done,
    );
    h.reset_thread_ephemeral();
    h.session_initialized = true;
    let next = send(&mut h, 8);
    heard(&mut h, lifecycle(&next, "started"));
    let steer = queue_steer(&mut h);
    assert!(heard(&mut h, cleared(user_steer(&steer))).is_empty());
    start_steer(&mut h, &steer);
}

#[test]
fn stopping_after_clear_does_not_drop_a_steer_claude_took() {
    let (mut h, command, uuid) = after_clear();
    let mut events = heard(&mut h, cleared(lifecycle(&uuid, "started")));
    h.cancel_prompt("s", Some(7));
    events.extend(heard(&mut h, cleared(finish(&command, json!([]))[1].clone())));
    events.extend(cancel_steer_reply(&mut h, &uuid, "success", false));
    assert!(
        matches!(
            events.as_slice(),
            [
                HarnessEvent::SteerAnswered {
                    steer: 1,
                    taken: Ok(())
                },
                HarnessEvent::PromptFinished {
                    turn: 7,
                    outcome: TurnOutcome::Stopped,
                    ..
                }
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn a_late_steer_after_clear_keeps_its_turn_and_stop() {
    for stop in [false, true] {
        let (mut h, command, uuid) = after_clear();
        assert!(heard(&mut h, cleared(finish(&command, json!([]))[1].clone())).is_empty());
        if stop {
            h.cancel_prompt("s", Some(7));
        }
        assert!(heard(&mut h, user_steer(&uuid)).is_empty());
        accept_steer(&mut h, cleared(user_steer(&uuid)));
        let result = finish(&uuid, json!([]))[1].clone();
        assert!(heard(&mut h, result.clone()).is_empty());
        let expected = if stop { TurnOutcome::Stopped } else { TurnOutcome::Done };
        end_steer(&mut h, cleared(result), expected);
    }
}

fn initializing_steer() -> (ClaudeHarness, String) {
    let (mut h, command, uuid) = steering();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    let mut begin = init();
    begin["user_message_uuids"] = json!([uuid]);
    accept_steer(&mut h, begin);
    (h, uuid)
}

fn cancel_steer_reply(h: &mut ClaudeHarness, uuid: &str, subtype: &str, cancelled: bool) -> Vec<HarnessEvent> {
    h.pending_controls.insert(
        "cancel".into(),
        PendingControl::CancelAsyncMessage {
            steer_id: 1,
            uuid: uuid.to_owned(),
        },
    );
    heard(
        h,
        json!({"type":"control_response","response":{
            "subtype":subtype,"request_id":"cancel","response":{"cancelled":cancelled}
        }}),
    )
}

#[test]
fn an_in_flight_cancellation_cannot_reverse_an_acknowledged_steer() {
    for stop in [false, true] {
        for (subtype, cancelled) in [("success", false), ("error", false), ("success", true)] {
            let (mut h, uuid) = initializing_steer();
            if stop {
                h.cancel_prompt("s", Some(7));
            }
            assert!(cancel_steer_reply(&mut h, &uuid, subtype, cancelled).is_empty());
            assert!(heard(&mut h, lifecycle(&uuid, "started")).is_empty());
            assert!(heard(&mut h, user_steer(&uuid)).is_empty());
            assert_eq!(h.stop_requested, stop);
            let expected = if stop { TurnOutcome::Stopped } else { TurnOutcome::Done };
            steering_result(&mut h, &uuid, expected);
            next_prompt(&mut h);
        }
    }
}

#[test]
fn a_confirmed_cancellation_before_initialization_releases_the_turn() {
    let (mut h, command, uuid) = steering();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    let events = cancel_steer_reply(&mut h, &uuid, "success", true);
    assert!(
        matches!(
            events.as_slice(),
            [
                HarnessEvent::SteerAnswered {
                    steer: 1,
                    taken: Err(_)
                },
                HarnessEvent::PromptFinished {
                    turn: 7,
                    outcome: TurnOutcome::Done,
                    ..
                }
            ]
        ),
        "{events:?}"
    );
    next_prompt(&mut h);
}

#[test]
fn another_sessions_init_cannot_redirect_a_late_steers_result() {
    for accepted in [true, false] {
        let (mut h, command, uuid) = steering();
        assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
        if accepted {
            start_steer(&mut h, &uuid);
        }
        let mut other = init();
        other["user_message_uuids"] = json!([uuid]);
        other["session_id"] = json!("other");
        assert!(heard(&mut h, other).is_empty());
        if !accepted {
            start_steer(&mut h, &uuid);
        }
        let mut result = finish(&uuid, json!([]))[1].clone();
        result["session_id"] = json!("other");
        let events = heard(&mut h, result);
        assert!(events.is_empty(), "{events:?}");
        steering_result(&mut h, &uuid, TurnOutcome::Done);
        next_prompt(&mut h);
    }
}

fn check_steer_reply(frame: Value) {
    for explicit in [false, true] {
        let (mut h, uuid) = if explicit {
            let (mut h, command, uuid) = steering();
            assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
            start_steer(&mut h, &uuid);
            (h, uuid)
        } else {
            initializing_steer()
        };
        let mut other = frame.clone();
        other["session_id"] = json!("other");
        let events = heard(&mut h, other);
        assert!(events.is_empty(), "{events:?}");
        let reply = heard(&mut h, crate::claude::tests::spoken());
        assert!(
            matches!(reply.as_slice(), [HarnessEvent::TextChunk { text, .. }] if text == "Back."),
            "{reply:?}"
        );
        let mut current = frame.clone();
        current["session_id"] = json!("s");
        for reply in [frame.clone(), current] {
            let events = heard(&mut h, reply);
            assert!(
                matches!(events.as_slice(), [HarnessEvent::TextChunk { .. }]),
                "{events:?}"
            );
        }
        steering_result(&mut h, &uuid, TurnOutcome::Done);
    }
}

#[test]
fn another_sessions_assistant_reply_cannot_reach_a_late_steer() {
    check_steer_reply(crate::claude::tests::spoken());
}

#[test]
fn another_sessions_stream_cannot_reach_or_suppress_a_late_steers_reply() {
    check_steer_reply(json!({"type":"stream_event","event":{"type":"content_block_delta",
        "delta":{"type":"text_delta","text":"Unrelated."}}}));
}

fn combined_reply(joined: bool, stop: bool) {
    let (mut h, command, first) = steering();
    let second = |h: &mut ClaudeHarness| {
        assert!(h.can_steer("s"));
        h.steer("t", 2, "s", None, Default::default(), "And another.");
        h.pending_steers.last().unwrap().uuid.clone()
    };
    let pending = (!joined).then(|| second(&mut h));
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    start_steer(&mut h, &first);
    let mut begin = init();
    if joined {
        begin["user_message_uuids"] = json!([first]);
        assert!(heard(&mut h, begin.clone()).is_empty());
    }
    let second = pending.unwrap_or_else(|| second(&mut h));
    let mut result = finish(if joined { &first } else { &second }, json!([]))[1].clone();
    result["user_message_uuids"] = json!([first, second]);
    assert!(heard(&mut h, result.clone()).is_empty());
    let events = heard(&mut h, lifecycle(&second, "started"));
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::SteerAnswered {
                steer: 2,
                taken: Ok(())
            }]
        ),
        "{events:?}"
    );
    if !joined {
        begin["user_message_uuids"] = json!([first, second]);
        assert!(heard(&mut h, begin).is_empty());
    }
    for (key, value) in [
        ("user_message_uuid", json!(command)),
        ("user_message_uuids", json!([])),
        ("user_message_uuids", json!([command, second])),
        ("user_message_uuids", json!([first, second, command])),
        ("user_message_uuids", json!([first, null])),
    ] {
        let mut unrelated = result.clone();
        unrelated[key] = value;
        let events = heard(&mut h, unrelated);
        assert!(events.is_empty(), "{key}: {events:?}");
    }
    if stop {
        h.cancel_prompt("s", Some(7));
    }
    let expected = if stop { TurnOutcome::Stopped } else { TurnOutcome::Done };
    end_steer(&mut h, result, expected);
    next_prompt(&mut h);
}

#[test]
fn two_waiting_steers_can_share_a_late_result() {
    for stop in [false, true] {
        combined_reply(false, stop);
    }
}

#[test]
fn another_message_can_join_a_late_steers_result() {
    for stop in [false, true] {
        combined_reply(true, stop);
    }
}

fn queue_clear(h: &mut ClaudeHarness) -> (String, Value) {
    h.session_to_thread.insert("s".into(), "t".into());
    h.steer("t", 1, "s", None, Default::default(), "/clear");
    let uuid = h.pending_steers[0].uuid.clone();
    let reset = json!({"type":"conversation_reset", "session_id":"s", "user_message_uuid":uuid,
        "new_conversation_id":"reset-marker", "uuid":"reset-marker"});
    (uuid, reset)
}

fn late_clear() -> (ClaudeHarness, String, String, Value) {
    let (mut h, command) = person();
    let (uuid, reset) = queue_clear(&mut h);
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    (h, command, uuid, reset)
}

#[test]
fn a_second_late_clear_cannot_return_to_the_original_session() {
    let (mut h, command) = prompt_after_clear();
    let (uuid, reset) = queue_clear(&mut h);
    assert!(heard(&mut h, cleared(finish(&command, json!([]))[1].clone())).is_empty());
    accept_steer(&mut h, cleared(lifecycle(&uuid, "started")));
    assert!(heard(&mut h, cleared(reset)).is_empty());
    let mut begin = init();
    begin["user_message_uuids"] = json!([uuid]);
    let mut result = finish(&uuid, json!([]))[1].clone();
    result["user_message_uuids"] = json!([uuid]);
    for session in ["after-clear", "s"] {
        begin["session_id"] = json!(session);
        result["session_id"] = json!(session);
        assert!(heard(&mut h, begin.clone()).is_empty());
        let events = heard(&mut h, result.clone());
        assert!(events.is_empty(), "{session}: {events:?}");
    }
    begin["session_id"] = json!("after-second-clear");
    result["session_id"] = json!("after-second-clear");
    assert!(heard(&mut h, begin).is_empty());
    end_steer(&mut h, result, TurnOutcome::Done);
}

#[test]
fn a_reset_keeps_a_refusal_of_another_queued_message() {
    for state in ["cancelled", "discarded", "refused"] {
        let (mut h, command, other) = steering();
        h.steer("t", 2, "s", None, Default::default(), "/clear");
        let clear = h.pending_steers[1].uuid.clone();
        assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
        let reset = json!({"type":"conversation_reset", "session_id":"s", "user_message_uuid":clear,
            "new_conversation_id":"reset-marker"});
        let events = heard(&mut h, reset);
        assert!(matches!(
            events.as_slice(),
            [HarnessEvent::SteerAnswered {
                steer: 2,
                taken: Ok(())
            }]
        ));
        let mut rejected = lifecycle(&other, state);
        rejected.as_object_mut().unwrap().remove("session_id");
        let events = heard(&mut h, rejected);
        assert!(
            matches!(
                events.as_slice(),
                [HarnessEvent::SteerAnswered {
                    steer: 1,
                    taken: Err(_)
                }]
            ),
            "{events:?}"
        );
        assert!(cancel_steer_reply(&mut h, &other, "success", false).is_empty());
        let mut begin = cleared(init());
        begin["user_message_uuids"] = json!([clear]);
        assert!(heard(&mut h, begin).is_empty());
        end_steer(&mut h, cleared(finish(&clear, json!([]))[1].clone()), TurnOutcome::Done);
        next_prompt(&mut h);
    }
}

#[test]
fn a_late_clear_can_change_sessions_when_claude_reports_the_reset() {
    let (mut h, command, uuid, reset) = late_clear();
    start_steer(&mut h, &uuid);
    let mut begin = cleared(init());
    begin["user_message_uuids"] = json!([uuid]);
    let result = finish(&uuid, json!([]))[1].clone();
    for (key, value) in [
        ("session_id", json!("other")),
        ("user_message_uuid", json!(command)),
        ("isReplay", json!(true)),
        ("parent_tool_use_id", json!("child")),
        ("new_conversation_id", json!("")),
    ] {
        let mut unrelated = reset.clone();
        unrelated[key] = value;
        assert!(heard(&mut h, unrelated).is_empty());
        assert!(heard(&mut h, begin.clone()).is_empty());
        assert!(heard(&mut h, cleared(result.clone())).is_empty());
    }
    assert!(heard(&mut h, reset).is_empty());
    assert!(heard(&mut h, begin.clone()).is_empty());
    begin["session_id"] = json!("s");
    assert!(heard(&mut h, begin).is_empty());
    assert!(heard(&mut h, result.clone()).is_empty());
    end_steer(&mut h, cleared(result), TurnOutcome::Done);
}

fn initialized_without_ack(h: &mut ClaudeHarness, uuid: &str) -> Vec<HarnessEvent> {
    let mut begin = init();
    begin["user_message_uuids"] = json!([uuid]);
    heard(h, begin)
}

#[test]
fn an_initialized_steer_can_finish_without_a_separate_start_or_echo() {
    let (mut h, command, uuid) = steering();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    let mut events = initialized_without_ack(&mut h, &uuid);
    events.extend(heard(&mut h, crate::claude::tests::spoken()));
    events.extend(heard(&mut h, finish(&uuid, json!([]))[1].clone()));
    assert!(
        matches!(
            events.as_slice(),
            [
                HarnessEvent::SteerAnswered {
                    steer: 1,
                    taken: Ok(())
                },
                HarnessEvent::TextChunk { .. },
                HarnessEvent::PromptFinished {
                    turn: 7,
                    outcome: TurnOutcome::Done,
                    ..
                }
            ]
        ),
        "{events:?}"
    );
    next_prompt(&mut h);
}

#[test]
fn stop_reaches_an_initialized_steer_without_waiting_for_a_separate_start_or_echo() {
    for before in [false, true] {
        let (mut h, command, uuid) = steering();
        assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
        if before {
            h.cancel_prompt("s", Some(7));
        }
        let events = initialized_without_ack(&mut h, &uuid);
        if !before {
            h.cancel_prompt("s", Some(7));
        }
        assert!(h.stop_requested, "{events:?}");
        steering_result(&mut h, &uuid, TurnOutcome::Stopped);
    }
}

#[test]
fn exit_after_steer_init_cannot_report_the_steer_as_untaken() {
    let (mut h, command, uuid) = steering();
    let mut result = finish(&command, json!([]))[1].clone();
    result["is_error"] = json!(true);
    result["errors"] = json!(["Original failure."]);
    assert!(heard(&mut h, result).is_empty());
    let mut events = initialized_without_ack(&mut h, &uuid);
    events.extend(until_exit(&mut h));
    assert!(
        matches!(
            events.as_slice(),
            [
                HarnessEvent::SteerAnswered {
                    steer: 1,
                    taken: Ok(())
                },
                HarnessEvent::PromptFinished {
                    turn: 7,
                    outcome: TurnOutcome::Failed(_),
                    ..
                },
                HarnessEvent::Exited
            ]
        ),
        "{events:?}"
    );
}

fn after_unattributed_init(begin: Value) {
    for stop in [false, true] {
        for echo in [false, true] {
            let (mut h, command, uuid) = steering();
            assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
            if stop {
                h.cancel_prompt("s", Some(7));
            }
            assert!(heard(&mut h, begin.clone()).is_empty());
            let accepted = if echo {
                user_steer(&uuid)
            } else {
                lifecycle(&uuid, "started")
            };
            accept_steer(&mut h, accepted);
            assert_eq!(h.stop_requested, stop);
            let outcome = if stop { TurnOutcome::Stopped } else { TurnOutcome::Done };
            steering_result(&mut h, &uuid, outcome);
            next_prompt(&mut h);
        }
    }
}

#[test]
fn a_bare_init_cannot_detach_a_late_steer() {
    after_unattributed_init(init());
}

#[test]
fn a_child_or_replay_init_cannot_detach_a_late_steer() {
    for (key, value) in [
        ("parent_tool_use_id", json!("child")),
        ("agent_id", json!("agent")),
        ("isReplay", json!(true)),
        ("session_id", json!("other")),
    ] {
        let mut other = init();
        other[key] = value;
        after_unattributed_init(other);
    }
}

#[test]
fn a_bare_init_still_begins_a_callback_if_the_steer_is_cancelled() {
    let (mut h, command, uuid) = steering();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    assert!(heard(&mut h, init()).is_empty());
    let events = heard(&mut h, lifecycle(&uuid, "cancelled"));
    assert!(
        matches!(
            events.as_slice(),
            [
                HarnessEvent::SteerAnswered {
                    steer: 1,
                    taken: Err(_)
                },
                HarnessEvent::PromptFinished {
                    turn: 7,
                    outcome: TurnOutcome::Done,
                    ..
                },
                HarnessEvent::OwnTurnBegan {
                    source: OwnTurnSource::Callback,
                    ..
                }
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn a_combined_init_can_acknowledge_only_messages_queued_for_this_turn() {
    let (mut h, command, first) = steering();
    h.steer("t", 2, "s", None, Default::default(), "And another.");
    let second = h.pending_steers[1].uuid.clone();
    assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
    let mut begin = init();
    begin["user_message_uuids"] = json!([first, command]);
    assert!(heard(&mut h, begin.clone()).is_empty());
    begin["user_message_uuids"] = json!([first, second]);
    let events = heard(&mut h, begin);
    assert!(
        matches!(
            events.as_slice(),
            [
                HarnessEvent::SteerAnswered {
                    steer: 1,
                    taken: Ok(())
                },
                HarnessEvent::SteerAnswered {
                    steer: 2,
                    taken: Ok(())
                }
            ]
        ),
        "{events:?}"
    );
    assert!(heard(&mut h, lifecycle(&first, "started")).is_empty());
    assert!(heard(&mut h, user_steer(&second)).is_empty());
    let mut result = finish(&second, json!([]))[1].clone();
    result["user_message_uuids"] = json!([first, second]);
    end_steer(&mut h, result, TurnOutcome::Done);
    next_prompt(&mut h);
}

#[test]
fn only_the_session_initialized_for_a_late_clear_can_finish_it() {
    for started in [false, true] {
        for stop in [false, true] {
            let (mut h, command, uuid, reset) = late_clear();
            if started {
                start_steer(&mut h, &uuid);
            }
            if stop {
                h.cancel_prompt("s", Some(7));
            }
            for (key, value) in [
                ("session_id", json!("other")),
                ("user_message_uuid", json!(command)),
                ("user_message_uuids", json!([uuid, command])),
                ("parent_tool_use_id", json!("child")),
                ("is_replay", json!(true)),
                ("new_conversation_id", json!(" ")),
            ] {
                let mut unrelated = reset.clone();
                unrelated[key] = value;
                assert!(heard(&mut h, unrelated).is_empty());
            }
            if started {
                assert!(heard(&mut h, reset).is_empty());
            } else {
                accept_steer(&mut h, reset);
            }
            assert_eq!(h.stop_requested, stop);
            assert!(cancel_steer_reply(&mut h, &uuid, "success", false).is_empty());
            assert!(heard(&mut h, init()).is_empty());
            let mut begin = cleared(init());
            begin["user_message_uuids"] = json!([uuid]);
            let mut result = finish(&uuid, json!([]))[1].clone();
            result["user_message_uuids"] = json!([uuid]);
            assert!(heard(&mut h, cleared(init())).is_empty());
            assert!(heard(&mut h, cleared(result.clone())).is_empty());
            for (key, value) in [
                ("session_id", json!("s")),
                ("session_id", json!(" ")),
                ("user_message_uuids", json!([command])),
                ("user_message_uuids", json!([uuid, command])),
                ("parent_tool_use_id", json!("child")),
                ("isReplay", json!(true)),
                ("origin", json!({"kind":"task-notification"})),
            ] {
                let mut unrelated = begin.clone();
                unrelated[key] = value;
                assert!(heard(&mut h, unrelated).is_empty());
                assert!(heard(&mut h, cleared(result.clone())).is_empty());
            }
            for session in ["other", "s", "reset-marker"] {
                result["session_id"] = json!(session);
                assert!(heard(&mut h, result.clone()).is_empty());
            }
            assert!(heard(&mut h, begin.clone()).is_empty());
            for session in ["other", "s", "reset-marker"] {
                begin["session_id"] = json!(session);
                result["session_id"] = json!(session);
                assert!(heard(&mut h, begin.clone()).is_empty());
                assert!(heard(&mut h, result.clone()).is_empty());
            }
            assert!(heard(&mut h, cleared(lifecycle(&uuid, "started"))).is_empty());
            let expected = if stop { TurnOutcome::Stopped } else { TurnOutcome::Done };
            end_steer(&mut h, cleared(result), expected);
            next_prompt(&mut h);
        }
    }
}

#[test]
fn a_steer_joining_an_unattributed_callback_can_finish_with_the_callback_result() {
    for named in [false, true] {
        for stop in [false, true] {
            let (mut h, command, uuid) = steering();
            assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
            assert!(heard(&mut h, init()).is_empty());
            start_steer(&mut h, &uuid);
            assert!(cancel_steer_reply(&mut h, &uuid, "success", false).is_empty());
            if stop {
                h.cancel_prompt("s", Some(7));
            }
            let mut result = crate::claude::tests::reported("success");
            result["session_id"] = json!("s");
            if named {
                result["user_message_uuid"] = json!(uuid);
                result["user_message_uuids"] = json!([uuid]);
            }
            for (key, value) in [
                ("session_id", json!("other")),
                ("user_message_uuid", json!(command)),
                ("user_message_uuids", json!([uuid, command])),
                ("parent_tool_use_id", json!("child")),
                ("agent_id", json!("other")),
                ("isReplay", json!(true)),
                ("wakeup_source", json!("timer")),
                ("origin", json!({"kind":"other"})),
            ] {
                let mut unrelated = result.clone();
                unrelated[key] = value;
                assert!(heard(&mut h, unrelated).is_empty(), "{key}");
            }
            let expected = if stop { TurnOutcome::Stopped } else { TurnOutcome::Done };
            end_steer(&mut h, result, expected);
            next_prompt(&mut h);
        }
    }
}

#[test]
fn a_named_steer_init_rules_out_a_result_from_an_unattributed_callback() {
    for bare in [false, true] {
        let (mut h, command, uuid) = steering();
        assert!(heard(&mut h, finish(&command, json!([]))[1].clone()).is_empty());
        if bare {
            assert!(heard(&mut h, init()).is_empty());
        }
        start_steer(&mut h, &uuid);
        let mut begin = init();
        begin["user_message_uuids"] = json!([uuid]);
        assert!(heard(&mut h, begin).is_empty());
        let mut callback = crate::claude::tests::reported("success");
        callback["session_id"] = json!("s");
        assert!(heard(&mut h, callback.clone()).is_empty());
        callback["user_message_uuid"] = json!(uuid);
        assert!(heard(&mut h, callback).is_empty());
        steering_result(&mut h, &uuid, TurnOutcome::Done);
    }
}

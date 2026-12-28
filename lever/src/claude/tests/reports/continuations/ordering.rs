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

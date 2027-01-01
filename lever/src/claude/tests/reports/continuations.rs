mod ordering;

use super::*;

fn another_turn(h: &mut ClaudeHarness) {
    let command = send(h, 8);
    heard(h, lifecycle(&command, "started"));
    heard(h, hook("lever-prompt", "UserPromptSubmit", "other"));
    let mut begin = init();
    begin["user_message_uuids"] = json!([command]);
    heard(h, begin);
    let [mut stop, result] = finish(&command, json!([]));
    stop["request"]["input"]["prompt_id"] = json!("other");
    heard(h, stop);
    heard(h, result);
}

fn follow_up(h: &mut ClaudeHarness, agent: bool) -> Vec<HarnessEvent> {
    for event in launch(agent, "nested", "nested-run", "second-call") {
        heard(h, event);
    }
    let result = json!({"type":"result","session_id":"s","subtype":"success","is_error":false,
        "origin":{"kind":"task-notification","producer":"session-task","runId":"run"}});
    assert!(matches!(
        heard(h, result).as_slice(),
        [HarnessEvent::OwnTurnFinished { .. }]
    ));
    another_turn(h);
    let [notification, submit, begin] = report("nested", "nested-run", "second-call", "last");
    heard(h, notification);
    heard(h, submit);
    let events = heard(h, begin);
    assert!(h.reporting_request().is_none());
    for event in calling("late", "last") {
        heard(h, event);
    }
    assert!(!claim(h, "late"));
    events
}

fn nested_report(grant: bool) {
    for agent in [false, true] {
        let mut h = waiting();
        if !grant {
            h.revoke_background_request(None);
        }
        assert_eq!(try_report(&mut h), grant);
        let events = follow_up(&mut h, agent);
        assert!(
            matches!(
                events.as_slice(),
                [HarnessEvent::OwnTurnBegan {source: OwnTurnSource::Report {turn: 7, reference}, ..}]
                    if !reference.is_empty()
            ),
            "{events:?}"
        );
    }
}

#[test]
fn goal_continuation_a_reports_own_background_work_keeps_its_origin() {
    nested_report(true);
}

#[test]
fn goal_continuation_a_report_without_a_grant_still_owns_its_background_work() {
    nested_report(false);
}

#[test]
fn goal_continuation_a_scheduled_jobs_background_work_remains_independent() {
    for agent in [false, true] {
        let mut h = waiting();
        let mut start = lifecycle("scheduled", "started");
        start["wakeup_source"] = json!("schedule_wakeup");
        heard(&mut h, start);
        let mut submit = hook("lever-prompt", "UserPromptSubmit", "scheduled");
        submit["request"]["input"]["prompt"] = json!("Check the map");
        heard(&mut h, submit);
        assert!(matches!(
            heard(&mut h, init()).as_slice(),
            [HarnessEvent::OwnTurnBegan {
                source: OwnTurnSource::Scheduled,
                ..
            }]
        ));
        let events = follow_up(&mut h, agent);
        assert!(
            matches!(
                events.as_slice(),
                [HarnessEvent::OwnTurnBegan {
                    source: OwnTurnSource::Scheduled,
                    ..
                }]
            ),
            "{events:?}"
        );
    }
}

#[test]
fn goal_continuation_stopping_an_idle_helper_preserves_its_racing_report_origin() {
    let (mut h, command) = person();
    for event in launch(true, "helper", "run", "agent").into_iter().chain(finish(
        &command,
        json!([{"id":"helper","type":"subagent","status":"running"}]),
    )) {
        heard(&mut h, event);
    }
    another_turn(&mut h);
    h.revoke_background_request(Some(7));
    h.cancel_session("helper");
    h.cancel_prompt("s", None);
    let [notification, submit, begin] = report("helper", "run", "agent", "late");
    heard(&mut h, notification);
    heard(&mut h, submit);
    let events = heard(&mut h, begin);
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::OwnTurnBegan {
                source: OwnTurnSource::Report { turn: 7, .. },
                ..
            }]
        ),
        "{events:?}"
    );
    assert!(h.reporting_request().is_none());
}

#[test]
fn goal_continuation_stopping_the_idle_prompt_preserves_a_report_already_announced() {
    let mut h = waiting();
    let [notification, submit, begin] = report("draft", "run", "bash", "report");
    heard(&mut h, notification);
    h.revoke_background_request(None);
    h.cancel_prompt("s", None);
    heard(&mut h, submit);
    let events = heard(&mut h, begin);
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::OwnTurnBegan {
                source: OwnTurnSource::Report { turn: 7, .. },
                ..
            }]
        ),
        "{events:?}"
    );
    assert!(h.reporting_request().is_none());
}

#[test]
fn goal_continuation_abandoning_a_report_spares_an_independent_command() {
    let mut h = waiting();
    assert!(try_report(&mut h));
    h.step_work.moved("unrelated".into(), "earlier".into());
    h.abandon_own_turn("s");
    assert!(h.own_turn_abandoned().is_some());
    assert_eq!(h.step_work.take_to_stop(None), ["earlier"]);
    assert!(h.reporting_request().is_none());
}

#[test]
fn goal_continuation_background_execution_is_visible_before_the_tool_result() {
    let (mut h, _) = person();
    let [tool, start] = launch(false, "draft", "run", "bash");
    heard(&mut h, tool);
    let events = heard(&mut h, start);
    assert!(
        matches!(events.as_slice(),
        [HarnessEvent::Act {harness_call_id, state: Some(state), is_new: false, ..}]
            if harness_call_id == "bash" && state == "background"),
        "{events:?}"
    );
}

fn late_origin(h: &mut ClaudeHarness, submit: Value, begin: Value) {
    assert!(!h.starting_own_turn());
    h.revoke_background_request(None);
    heard(h, submit);
    assert!(h.starting_own_turn());
    let events = heard(h, begin);
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::OwnTurnBegan {
                source: OwnTurnSource::Report { turn: 7, .. },
                ..
            }]
        ),
        "{events:?}"
    );
    assert!(!h.starting_own_turn());
    assert!(h.reporting_request().is_none());
}

#[test]
fn goal_arrival_a_notification_heard_during_a_turn_does_not_hold_the_next_message() {
    let mut h = waiting();
    let command = send(&mut h, 8);
    heard(&mut h, lifecycle(&command, "started"));
    heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "other"));
    let mut start = init();
    start["user_message_uuids"] = json!([command]);
    heard(&mut h, start);
    let [notification, submit, begin] = report("draft", "run", "bash", "late");
    heard(&mut h, notification);
    let [mut stop, result] = finish(&command, json!([]));
    stop["request"]["input"]["prompt_id"] = json!("other");
    heard(&mut h, stop);
    heard(&mut h, result);
    late_origin(&mut h, submit, begin);
}

fn waiting_for_two() -> ClaudeHarness {
    let (mut h, command) = person();
    let tasks =
        json!([{"id":"draft","type":"shell","status":"running"},{"id":"map","type":"shell","status":"running"}]);
    for event in launch(false, "draft", "run", "bash")
        .into_iter()
        .chain(launch(false, "map", "second", "check"))
        .chain(finish(&command, tasks))
    {
        heard(&mut h, event);
    }
    h
}

#[test]
fn goal_arrival_one_report_may_cover_two_completions_without_holding_the_next_message() {
    let mut h = waiting_for_two();
    let [first, start, init] = report("draft", "run", "bash", "report");
    let [second, submit, begin] = report("map", "second", "check", "late");
    heard(&mut h, first);
    heard(&mut h, second);
    assert!(h.starting_own_turn());
    heard(&mut h, start);
    heard(&mut h, init);
    heard(
        &mut h,
        json!({"type":"result","session_id":"s","subtype":"success","is_error":false,
        "origin":{"kind":"task-notification","producer":"session-task","runId":"run"}}),
    );
    late_origin(&mut h, submit, begin);
}

fn prompt_behind_report() -> (ClaudeHarness, String) {
    let mut h = waiting();
    let [notification, submit, begin] = report("draft", "run", "bash", "late");
    heard(&mut h, notification);
    let command = send(&mut h, 8);
    heard(&mut h, submit);
    assert!(matches!(
        heard(&mut h, begin).as_slice(),
        [HarnessEvent::OwnTurnBegan { .. }]
    ));
    (h, command)
}

#[test]
fn a_report_leaves_a_refusal_bound_to_the_prompt_it_preceded() {
    let (mut h, command) = prompt_behind_report();
    let refused = heard(&mut h, lifecycle(&command, "refused"));
    assert!(matches!(refused.as_slice(), [HarnessEvent::PromptFinished {
        turn: 8, outcome: crate::harness::TurnOutcome::Failed(failure), ..
    }] if failure.prompt_refused));
    assert!(heard(&mut h, lifecycle(&command, "refused")).is_empty());
}

#[test]
fn a_queued_prompt_checks_its_own_first_job_after_the_report_finishes() {
    for split in [true, false] {
        for allowed in [true, false] {
            let (mut h, command) = prompt_behind_report();
            h.own_turn_recorded(9);
            let mut start = init();
            start["user_message_uuids"] = json!([command]);
            let args = json!({"prompt":"Draft","cron":"12 8 * * *"});
            let mut schedule = hook("lever-schedule", "PreToolUse", "next");
            schedule["request"]["tool_use_id"] = json!("call");
            schedule["request"]["input"]["tool_use_id"] = json!("call");
            schedule["request"]["input"]["tool_name"] = json!("CronCreate");
            schedule["request"]["input"]["tool_input"] = args.clone();
            let mut prompt = vec![
                lifecycle(&command, "started"),
                hook("lever-prompt", "UserPromptSubmit", "next"),
                start,
                assistant("call", "CronCreate", args),
                schedule,
            ];
            h.schedule.after_turn_change.push(
                json!({"type":"result","session_id":"s","subtype":"success","is_error":false,
                "origin":{"kind":"task-notification","producer":"session-task","runId":"run"}}),
            );
            if !split {
                h.schedule.after_turn_change.append(&mut prompt);
            }
            let events = h.read_with_schedule_check(&|_| panic!("the report still owns the turn"));
            assert!(matches!(events.as_slice(), [HarnessEvent::OwnTurnFinished { .. }]));
            h.schedule.after_turn_change.append(&mut prompt);
            let events = h.read_with_schedule_check(&|turn| {
                assert_eq!(turn, 8);
                if allowed { Ok(()) } else { Err("Assignment.".into()) }
            });
            assert!(matches!(
                events.first(),
                Some(HarnessEvent::PromptAccepted { turn: 8, .. })
            ));
            assert_eq!(h.scheduling(), allowed);
            assert_eq!(h.scheduled_session().is_some(), allowed);
            assert_eq!(h.schedule.hooks.len(), usize::from(allowed));
        }
    }
}

#[test]
fn goal_delayed_report_cannot_take_a_sent_but_unacknowledged_prompt() {
    let mut h = waiting();
    let [notification, submit, begin] = report("draft", "run", "bash", "late");
    heard(&mut h, notification);
    let command = send(&mut h, 8);
    h.begin_background_request(BackgroundRequest {
        turn: 8,
        mode: "ask-first".into(),
        cwd: "/project".into(),
        revision: 1,
    });
    assert!(heard(&mut h, submit).is_empty());
    let events = heard(&mut h, begin);
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::OwnTurnBegan {
                source: OwnTurnSource::Report { turn: 7, .. },
                ..
            }]
        ),
        "{events:?}"
    );
    assert!(h.reporting_request().is_none());
    for event in calling("late-call", "late") {
        heard(&mut h, event);
    }
    assert!(!claim(&mut h, "late-call"));
    let events = heard(
        &mut h,
        json!({"type":"result","session_id":"s","subtype":"success","is_error":false,
        "origin":{"kind":"task-notification","producer":"session-task","runId":"run"}}),
    );
    assert!(
        matches!(events.as_slice(), [HarnessEvent::OwnTurnFinished { .. }]),
        "{events:?}"
    );
    assert!(matches!(
        heard(&mut h, lifecycle(&command, "started")).as_slice(),
        [HarnessEvent::PromptAccepted { turn: 8, .. }]
    ));
    heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "next"));
    let mut start = init();
    start["user_message_uuids"] = json!([command]);
    heard(&mut h, start);
    for event in calling("next-call", "next") {
        heard(&mut h, event);
    }
    assert!(claim(&mut h, "next-call"));
    let [_, result] = finish(&command, json!([]));
    let events = heard(&mut h, result);
    assert!(
        matches!(events.as_slice(), [HarnessEvent::PromptFinished { turn: 8, .. }]),
        "{events:?}"
    );
}

#[test]
fn goal_pending_prompt_keeps_only_its_own_unrevoked_background_access() {
    for revoke in [false, true] {
        let mut h = waiting();
        let [notification, submit, begin] = report("draft", "run", "bash", "late");
        heard(&mut h, notification);
        let command = send(&mut h, 8);
        h.begin_background_request(BackgroundRequest {
            turn: 8,
            mode: "ask-first".into(),
            cwd: "/project".into(),
            revision: 1,
        });
        heard(&mut h, submit);
        heard(&mut h, begin);
        h.revoke_background_request(Some(if revoke { 8 } else { 7 }));
        h.cancel_prompt("s", None);
        heard(
            &mut h,
            json!({"type":"result","session_id":"s","subtype":"error_during_execution","is_error":true,
            "origin":{"kind":"task-notification","producer":"session-task","runId":"run"}}),
        );
        heard(&mut h, lifecycle(&command, "started"));
        heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "second"));
        let mut start = init();
        start["user_message_uuids"] = json!([command]);
        heard(&mut h, start);
        let [mut stop, result] = finish(&command, json!([{"id":"map","type":"shell","status":"running"}]));
        stop["request"]["input"]["prompt_id"] = json!("second");
        for event in launch(false, "map", "second-run", "lookup")
            .into_iter()
            .chain([stop, result])
            .chain(report("map", "second-run", "lookup", "return"))
            .chain(calling("lookup-call", "return"))
        {
            heard(&mut h, event);
        }
        assert_eq!(claim(&mut h, "lookup-call"), !revoke);
    }
}

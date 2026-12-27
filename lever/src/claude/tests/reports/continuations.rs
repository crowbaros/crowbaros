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
    h.cancel_prompt("s");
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
    h.cancel_prompt("s");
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

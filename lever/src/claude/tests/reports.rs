mod continuations;

use super::{heard, idle_claude, lifecycle, send};
use crate::claude::ClaudeHarness;
use crate::harness::{BackgroundRequest, Harness, HarnessEvent, OwnTurnSource, TurnOutcome};
use proptest::prelude::*;
use serde_json::{Value, json};

fn hook(callback: &str, event: &str, prompt: &str) -> Value {
    json!({"type":"control_request","request_id":event,"request":{
        "subtype":"hook_callback","callback_id":callback,"input":{
            "hook_event_name":event,"session_id":"s","prompt_id":prompt,"permission_mode":"default"
        }
    }})
}

fn init() -> Value {
    json!({"type":"system","subtype":"init","session_id":"s","permissionMode":"default"})
}

fn assistant(id: &str, tool: &str, input: Value) -> Value {
    json!({"type":"assistant","session_id":"s","parent_tool_use_id":null,"message":{
        "role":"assistant","content":[{"type":"tool_use","id":id,"name":tool,"input":input}]
    }})
}

fn calling(id: &str, prompt: &str) -> [Value; 2] {
    let name = "mcp__crowbar__delegate_targets";
    let mut callback = hook("lever-delegation", "PreToolUse", prompt);
    callback["request"]["tool_use_id"] = json!(id);
    let input = &mut callback["request"]["input"];
    input["tool_use_id"] = json!(id);
    input["tool_name"] = json!(name);
    input["tool_input"] = json!({});
    input["mcp_server"] = json!({"name":"crowbar","source":"dynamic"});
    [assistant(id, name, json!({})), callback]
}

fn claim(h: &mut ClaudeHarness, id: &str) -> bool {
    h.claim_task_call(id, "delegate_targets", &json!({}), true) && h.task_call_current("s", id)
}

fn sending() -> (ClaudeHarness, String) {
    let mut h = idle_claude();
    h.session_initialized = true;
    h.caller.restore(Some(Vec::new()));
    h.caller.initialize("s", true, Some("2.1.358"));
    let command = send(&mut h, 7);
    h.begin_background_request(BackgroundRequest {
        turn: 7,
        mode: "ask-first".into(),
        cwd: "/project".into(),
        revision: 1,
    });
    (h, command)
}

fn person() -> (ClaudeHarness, String) {
    let (mut h, command) = sending();
    heard(&mut h, lifecycle(&command, "started"));
    heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "first"));
    let mut begin = init();
    begin["user_message_uuids"] = json!([command]);
    heard(&mut h, begin);
    (h, command)
}

fn launch(agent: bool, task: &str, run: &str, call: &str) -> [Value; 2] {
    let mut start = json!({"type":"system","subtype":"task_started","session_id":"s","task_id":task,
        "tool_use_id":call,"run_id":run,"is_backgrounded":true,"task_type":"local_bash"});
    if agent {
        start["task_type"] = json!("local_agent");
        start["subagent_type"] = json!("general-purpose");
        start["spawn_depth"] = json!(1);
    }
    [
        assistant(
            call,
            if agent { "Agent" } else { "Bash" },
            json!({"run_in_background":true}),
        ),
        start,
    ]
}

fn finish(command: &str, tasks: Value) -> [Value; 2] {
    let mut stop = hook("lever-schedule-stop", "Stop", "first");
    stop["request"]["input"]["background_tasks"] = tasks;
    let result = json!({"type":"result","session_id":"s","subtype":"success","is_error":false,
        "user_message_uuid":command});
    [stop, result]
}

fn report(task: &str, run: &str, call: &str, prompt: &str) -> [Value; 3] {
    let notification = json!({"type":"system","subtype":"task_notification","session_id":"s","task_id":task,
        "tool_use_id":call,"run_id":run,"output_file":"/tmp/example.output","status":"completed"});
    let mut submitted = hook("lever-prompt", "UserPromptSubmit", prompt);
    submitted["request"]["input"]["prompt"] = json!(format!(
        "<task-notification>\n<task-id>{task}</task-id>\n<tool-use-id>{call}</tool-use-id>\n<output-file>/tmp/example.output</output-file>\n<status>completed</status>\n<summary>Done</summary>\n</task-notification>"
    ));
    [notification, submitted, init()]
}

fn waiting() -> ClaudeHarness {
    let (mut h, command) = person();
    let tasks = json!([{"id":"draft","type":"shell","status":"running"}]);
    for event in launch(false, "draft", "run", "bash")
        .into_iter()
        .chain(finish(&command, tasks))
    {
        heard(&mut h, event);
    }
    h
}

fn try_report(h: &mut ClaudeHarness) -> bool {
    for event in report("draft", "run", "bash", "next")
        .into_iter()
        .chain(calling("read", "next"))
    {
        heard(h, event);
    }
    claim(h, "read")
}

fn report_without_access(h: &mut ClaudeHarness) {
    let [notification, submit, begin] = report("draft", "run", "bash", "next");
    heard(h, notification);
    heard(h, submit);
    let events = heard(h, begin);
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::OwnTurnBegan {
                source: OwnTurnSource::Report { turn: 7, reference }, ..
            }] if !reference.is_empty()
        ),
        "{events:?}"
    );
    assert!(h.reporting_request().is_none());
    for event in calling("read", "next") {
        heard(h, event);
    }
    assert!(!claim(h, "read"));
}

#[test]
fn goal_shutdown_a_finished_run_and_its_stale_stop_cannot_affect_a_new_launch() {
    let (mut h, _) = person();
    let start = |run: &str| launch(true, "helper", run, run)[1].clone();
    let end = |run: &str, state: &str| {
        json!({"type":"system","subtype":"task_notification","session_id":"s",
        "task_id":"helper","tool_use_id":run,"run_id":run,"status":state})
    };
    heard(&mut h, start("first"));
    heard(&mut h, end("first", "stopped"));
    h.cancel_session("helper");
    let events = heard(&mut h, start("second"));
    let [
        HarnessEvent::SubagentUpdated {
            harness_subagent_id: fresh,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_ne!(fresh, "helper");
    assert!(heard(&mut h, start("first")).is_empty());
    assert!(heard(&mut h, end("first", "stopped")).is_empty());
    h.cancel_session("helper");
    assert!(matches!(heard(&mut h, end("second","completed")).as_slice(),
        [HarnessEvent::SubagentUpdated { harness_subagent_id, state: Some(state), .. }]
        if harness_subagent_id == fresh && state == "done"));
}

#[test]
fn goal_shutdown_a_resumed_helper_can_ask_only_for_its_new_call() {
    for (tool, input) in [
        ("Bash", json!({"command":"cat draft.txt"})),
        ("AskUserQuestion", json!({"questions":[{"question":"Which draft?"}]})),
        ("EnterPlanMode", json!({})),
        ("ExitPlanMode", json!({"plan":"Read the draft"})),
        ("Agent", json!({"prompt":"Read the draft"})),
        ("Task", json!({"prompt":"Read the draft"})),
    ] {
        let (mut h, _) = person();
        let ask = |call: &str| {
            json!({"type":"control_request","request_id":call,"request":{
                "subtype":"can_use_tool","tool_name":tool,"input":input,
                "tool_use_id":call,"agent_id":"helper"
            }})
        };
        for (run, call) in [("first", "old"), ("second", "fresh")] {
            for frame in launch(true, "helper", run, run) {
                heard(&mut h, frame);
            }
            let mut usage = assistant(call, tool, input.clone());
            usage["parent_tool_use_id"] = json!(run);
            heard(&mut h, usage);
            if call == "old" {
                h.cancel_session("helper");
                heard(
                    &mut h,
                    json!({"type":"system","subtype":"task_notification","session_id":"s",
                "task_id":"helper","run_id":run,"tool_use_id":run,"status":"stopped"}),
                );
            }
        }
        assert!(heard(&mut h, ask("old")).is_empty());
        assert!(
            matches!(
                heard(&mut h, ask("fresh")).as_slice(),
                [HarnessEvent::PermissionRequested {
                    harness_subagent_id: Some(id),
                    ..
                }] if id != "helper"
            ),
            "{tool}"
        );
    }
}

#[test]
fn goal_shutdown_a_delayed_notice_of_an_earlier_launch_cannot_retire_the_next_report() {
    let [tool, start] = launch(true, "helper", "first", "start-first");
    let mut ended = report("helper", "first", "start-first", "discarded")[0].clone();
    ended["status"] = json!("stopped");
    let update = json!({"type":"system","subtype":"task_updated","session_id":"s","task_id":"helper",
        "tool_use_id":"start-first","run_id":"first","patch":{"status":"stopped"}});
    let mut by_run = update.clone();
    by_run.as_object_mut().unwrap().remove("tool_use_id");
    let current = launch(true, "helper", "second", "start-second")[1].clone();
    for stale in [Value::Null, start.clone(), ended.clone(), update, by_run, current] {
        let (mut h, command) = person();
        for event in [tool.clone(), start.clone(), ended.clone()]
            .into_iter()
            .chain(launch(true, "helper", "second", "start-second"))
            .chain(finish(
                &command,
                json!([{"id":"helper","type":"subagent","status":"running"}]),
            ))
            .chain([stale.clone()])
            .chain(report("helper", "second", "start-second", "complete"))
        {
            heard(&mut h, event);
        }
        assert!(h.reporting_request().is_some(), "{stale}");
    }
}

#[test]
fn goal_shutdown_reused_tasks_keep_distinct_unsubmitted_completions() {
    for agent in [true, false] {
        for older in [false, true] {
            let (mut h, command) = person();
            let [ended, previous, _] = report("helper", "first", "start-first", "previous");
            let [fresh, submit, begin] = report("helper", "second", "start-second", "latest");
            let kind = if agent { "subagent" } else { "shell" };
            for event in launch(agent, "helper", "first", "start-first")
                .into_iter()
                .chain([ended.clone()])
                .chain(launch(agent, "helper", "second", "start-second"))
                .chain(finish(
                    &command,
                    json!([{"id":"helper","type":kind,"status":"running"}]),
                ))
                .chain([ended, fresh.clone(), fresh, if older { previous } else { submit }])
            {
                heard(&mut h, event);
            }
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
            assert_eq!(h.reporting_request().is_some(), !older);
            let prompt = if older { "previous" } else { "latest" };
            for event in calling("read", prompt) {
                heard(&mut h, event);
            }
            assert_eq!(claim(&mut h, "read"), !older);
            assert!(!claim(&mut h, "read"));
        }
    }
}

#[test]
fn goal_shutdown_a_different_run_is_not_a_duplicate_launch() {
    let mut h = waiting();
    let [_, conflict] = launch(false, "draft", "another", "bash");
    heard(&mut h, conflict);
    assert!(!try_report(&mut h));
}

#[test]
fn goal_shutdown_a_replayed_command_does_not_displace_a_later_report() {
    let [tool, start] = launch(false, "draft", "one", "earlier");
    let first = report("draft", "one", "earlier", "old")[0].clone();
    let current = launch(false, "draft", "run", "bash")[1].clone();
    let stopped = json!({"type":"system","subtype":"task_updated","session_id":"s","task_id":"draft",
        "tool_use_id":"earlier","run_id":"one","patch":{"status":"stopped"}});
    let mut previous = first.clone();
    previous["status"] = json!("stopped");
    for (old_completion, replay) in [
        (first.clone(), start.clone()),
        (first.clone(), current),
        (first, stopped),
        (previous.clone(), previous),
    ] {
        let (mut h, command) = person();
        for event in [tool.clone(), start.clone(), old_completion]
            .into_iter()
            .chain(launch(false, "draft", "run", "bash"))
            .chain(finish(
                &command,
                json!([{"id":"draft","type":"shell","status":"running"}]),
            ))
        {
            heard(&mut h, event);
        }
        let events = heard(&mut h, replay.clone());
        assert!(events.is_empty(), "{replay} {events:?}");
        assert!(try_report(&mut h), "{replay}");
    }
}

#[test]
fn goal_review_claude_keeps_a_stopped_tasks_origin_without_its_access() {
    let mut h = waiting();
    h.revoke_background_request(Some(7));
    h.stop_task("draft");
    report_without_access(&mut h);
}

#[test]
fn goal_review_claude_keeps_the_first_tasks_origin_after_another_prompt() {
    for replay in [false, true] {
        let mut h = waiting();
        let command = send(&mut h, 8);
        h.begin_background_request(BackgroundRequest {
            turn: 8,
            mode: "ask-first".into(),
            cwd: "/project".into(),
            revision: 1,
        });
        heard(&mut h, lifecycle(&command, "started"));
        heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "second"));
        let mut begin = init();
        begin["user_message_uuids"] = json!([command]);
        heard(&mut h, begin);
        let [mut stop, result] = finish(&command, json!([]));
        stop["request"]["input"]["prompt_id"] = json!("second");
        heard(&mut h, stop);
        heard(&mut h, result);
        if replay {
            heard(&mut h, report("draft", "run", "bash", "next")[0].clone());
        }
        report_without_access(&mut h);
    }
}

#[test]
fn goal_review_claude_tracks_work_started_without_a_background_grant() {
    let (mut h, command) = person();
    h.revoke_background_request(None);
    let tasks = json!([{"id":"draft","type":"shell","status":"running"}]);
    for event in launch(false, "draft", "run", "bash")
        .into_iter()
        .chain(finish(&command, tasks))
    {
        heard(&mut h, event);
    }
    report_without_access(&mut h);
}

#[test]
fn goal_review_a_late_background_acknowledgement_cannot_cancel_another_command() {
    let mut h = idle_claude();
    h.step_work.moved("other".into(), "earlier".into());
    h.pending_controls.insert(
        "pending".into(),
        crate::claude::PendingControl::MoveToBackground {
            call_id: "mine".into(),
            task_id: "current".into(),
            turn: Some(7),
            stop: false,
        },
    );
    h.stop_requested = true;
    h.stop_moved_command("mine");
    heard(
        &mut h,
        json!({"type":"control_response","response":{
            "subtype":"success","request_id":"pending","response":{"backgrounded":true}
        }}),
    );
    assert_eq!(h.step_work.take_to_stop(None), ["earlier"]);
}

#[test]
fn an_unmatched_report_hook_can_bind_a_prompt_that_claude_refuses() {
    let mut h = waiting();
    let command = send(&mut h, 8);
    let [_, submit, begin] = report("draft", "run", "bash", "unmatched");
    let events = heard(&mut h, submit);
    assert!(
        matches!(events.as_slice(), [HarnessEvent::TurnBound { turn: 8, .. }]),
        "{events:?}"
    );
    assert!(
        heard(&mut h, begin)
            .iter()
            .all(|event| !matches!(event, HarnessEvent::PromptAccepted { .. }))
    );
    assert!(matches!(
        heard(&mut h, super::spoken()).as_slice(),
        [HarnessEvent::TextChunk { .. }]
    ));
    let events = heard(&mut h, lifecycle(&command, "refused"));
    assert!(
        matches!(events.as_slice(), [
            HarnessEvent::PromptFinished { turn: 8, outcome: TurnOutcome::Failed(failure), .. },
            HarnessEvent::OwnTurnBegan { .. },
        ] if failure.prompt_refused),
        "{events:?}"
    );
}

#[test]
fn goal_review_claude_needs_an_authentic_completion_in_the_same_session_to_name_the_origin() {
    for change in ["run", "file", "session", "replay", "close", "notification"] {
        let mut h = waiting();
        h.revoke_background_request(None);
        let [mut notification, mut submit, begin] = report("draft", "run", "bash", "next");
        match change {
            "run" => notification["run_id"] = json!("other"),
            "file" => notification["output_file"] = json!("/tmp/different.output"),
            "session" => notification["session_id"] = json!("other"),
            "replay" => submit["request"]["input"]["isReplay"] = json!(true),
            "close" => h.caller.initialize("s", true, Some("2.1.358")),
            _ => {}
        }
        if change != "notification" {
            heard(&mut h, notification);
        }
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
            "{change}: {events:?}"
        );
        assert!(h.reporting_request().is_none());
    }
}

proptest! {
    #[test]
    fn only_the_same_live_task_run_call_and_report_prompt_can_authorize_a_call(
        agent in any::<bool>(),
        task in "[a-z][a-z0-9]{1,25}",
        run in "[a-z0-9_-]{2,24}",
        call in "toolu_[a-zA-Z0-9]{3,25}",
        prompt in "prompt-[a-z0-9]{1,25}",
        change in prop_oneof![3 => Just("none"), 8 => prop::sample::select(vec![
            "launch","task","run","call","type","header","file","prompt","status","mode","session","id","input"
        ])],
    ) {
        let (mut h, command) = person();
        let [mut tool, start] = launch(agent, &task, &run, &call);
        let kind = if agent {"subagent"} else {"shell"};
        let [stop, result] = finish(&command, json!([{"id":task,"type":kind,"status":"running"}]));
        let [mut notification, mut submit, begin] = report(&task, &run, &call, &prompt);
        let [message, mut callback] = calling("read", &prompt);
        match change {
            "launch" => tool["message"]["content"][0]["id"] = json!("different"),
            "task" => notification["task_id"] = json!(format!("{task}2")),
            "run" => notification["run_id"] = json!(format!("{run}2")),
            "call" => notification["tool_use_id"] = json!(format!("{call}2")),
            "type" => notification["task_type"] = json!("local_workflow"),
            "header" => submit["request"]["input"]["prompt"] = report(&task,&run,"unrelated",&prompt)[1]["request"]["input"]["prompt"].clone(),
            "file" => notification["output_file"] = json!("/tmp/other.output"),
            "prompt" => callback["request"]["input"]["prompt_id"] = json!("first"),
            "status" => notification["status"] = json!("stopped"),
            "mode" => callback["request"]["input"]["permission_mode"] = json!("bypassPermissions"),
            "session" => callback["request"]["input"]["session_id"] = json!("another"),
            "id" => callback["request"]["tool_use_id"] = json!("different"),
            "input" => callback["request"]["input"]["tool_input"] = json!({"instance":"other"}),
            _ => {}
        }
        for event in [tool,start,stop,result,notification,submit,begin,message,callback] {
            heard(&mut h,event);
        }
        prop_assert_eq!(claim(&mut h,"read"),change=="none");
        prop_assert!(!claim(&mut h,"read"));
    }
}

#[test]
fn the_main_session_is_told_when_its_report_access_changed() {
    let mut h = waiting();
    for event in report("draft", "run", "bash", "next") {
        heard(&mut h, event);
    }
    let [message, mut callback] = calling("read", "next");
    heard(&mut h, message);
    callback["request"]["input"]["permission_mode"] = json!("bypassPermissions");
    let (decision, _) = h.caller.callback(&callback["request"]);
    let output = &decision["hookSpecificOutput"];
    let reason = output["permissionDecisionReason"].as_str().unwrap();
    assert_eq!(output["permissionDecision"], "deny");
    assert!(reason.contains("access") && reason.contains("person"), "{reason}");
    assert!(!claim(&mut h, "read"));
}

#[test]
fn a_mismatched_call_in_a_verified_report_is_explained_to_the_main_session() {
    for field in ["prompt_id", "tool_use_id", "tool_input"] {
        let mut h = waiting();
        for event in report("draft", "run", "bash", "next") {
            heard(&mut h, event);
        }
        let [message, mut callback] = calling("read", "next");
        heard(&mut h, message);
        callback["request"]["input"][field] = if field == "tool_input" {
            json!({"instance":"other"})
        } else {
            json!("unrelated")
        };
        let (decision, _) = h.caller.callback(&callback["request"]);
        let output = &decision["hookSpecificOutput"];
        let reason = output["permissionDecisionReason"].as_str().unwrap();
        assert_eq!(output["permissionDecision"], "deny");
        assert!(
            reason.contains("verify") && reason.contains("new message"),
            "{field}: {reason}"
        );
        assert!(!claim(&mut h, "read"));
    }
}

#[test]
fn only_a_successful_single_person_prompt_can_leave_work_for_a_report() {
    for change in [
        "no-request",
        "job",
        "replay",
        "wrong-mode",
        "missing-id",
        "second-id",
        "error",
        "other-result",
        "stale-stop",
    ] {
        let (mut h, command) = sending();
        let mut started = lifecycle(&command, "started");
        let mut prompt = hook("lever-prompt", "UserPromptSubmit", "first");
        let mut begin = init();
        begin["user_message_uuids"] = json!([command]);
        let [mut stop, mut result] = finish(&command, json!([{"id":"draft","type":"shell","status":"running"}]));
        match change {
            "no-request" => h.revoke_background_request(None),
            "job" => started["wakeup_source"] = json!("schedule_wakeup"),
            "replay" => prompt["request"]["input"]["isReplay"] = json!(true),
            "wrong-mode" => prompt["request"]["input"]["permission_mode"] = json!("bypassPermissions"),
            "missing-id" => begin = init(),
            "second-id" => begin["user_message_uuids"] = json!([command, "next"]),
            "error" => result["is_error"] = json!(true),
            "other-result" => result["user_message_uuid"] = json!("other"),
            "stale-stop" => stop["request"]["input"]["prompt_id"] = json!("earlier"),
            _ => unreachable!(),
        }
        for event in [started, prompt, begin]
            .into_iter()
            .chain(launch(false, "draft", "run", "bash"))
            .chain([stop, result])
        {
            heard(&mut h, event);
        }
        assert!(!try_report(&mut h), "{change}");
    }
}

#[test]
fn a_report_needs_each_link_from_the_main_launch_to_the_new_call() {
    for index in 0..9 {
        for fault in ["missing", "helper", "replay", "session"] {
            let (mut h, command) = person();
            let tasks = json!([{"id":"draft","type":"subagent","status":"running"}]);
            let events = launch(true, "draft", "run", "agent")
                .into_iter()
                .chain(finish(&command, tasks))
                .chain(report("draft", "run", "agent", "next"))
                .chain(calling("read", "next"));
            for (i, mut event) in events.enumerate() {
                if i == index {
                    match fault {
                        "missing" => continue,
                        "helper" => event["parent_tool_use_id"] = json!("helper"),
                        "replay" => event["isReplay"] = json!(true),
                        _ => event["session_id"] = json!("another"),
                    }
                }
                heard(&mut h, event);
            }
            assert!(!claim(&mut h, "read"), "{index} {fault}");
        }
    }
}

#[test]
fn moving_a_foreground_command_needs_the_same_live_run() {
    for change in [
        "none", "missing", "session", "run", "task", "replay", "helper", "stopped",
    ] {
        let (mut h, command) = person();
        let [tool, mut start] = launch(false, "draft", "run", "bash");
        start["is_backgrounded"] = json!(false);
        heard(&mut h, tool);
        heard(&mut h, start);
        let mut update = json!({"type":"system","subtype":"task_updated","session_id":"s",
            "task_id":"draft","run_id":"run","patch":{"is_backgrounded":true}});
        match change {
            "session" => update["session_id"] = json!("other"),
            "run" => update["run_id"] = json!("other"),
            "task" => update["task_id"] = json!("other"),
            "replay" => update["isReplay"] = json!(true),
            "helper" => update["parent_tool_use_id"] = json!("other"),
            "stopped" => update["patch"]["status"] = json!("stopped"),
            _ => {}
        }
        if change != "missing" {
            heard(&mut h, update);
        }
        for event in finish(&command, json!([{"id":"draft","type":"shell","status":"running"}])) {
            heard(&mut h, event);
        }
        assert_eq!(try_report(&mut h), change == "none", "{change}");
    }
}

#[test]
fn a_stop_of_the_original_turn_retires_pending_and_claimed_reports() {
    for stopped in [6, 7] {
        for active in [false, true] {
            let mut h = waiting();
            if active {
                assert!(try_report(&mut h));
            }
            h.revoke_background_request(Some(stopped));
            let allowed = if active {
                h.task_call_current("s", "read")
            } else {
                try_report(&mut h)
            };
            assert_eq!(allowed, stopped != 7);
        }
    }
}

#[test]
fn a_notification_cannot_give_a_scheduled_job_or_a_newer_request_the_old_turn() {
    for cause in [
        "job",
        "wakeup",
        "stop",
        "stop-task",
        "new",
        "queued",
        "other-mode",
        "unknown-mode",
        "reopen",
    ] {
        let mut h = waiting();
        match cause {
            "job" | "wakeup" => {
                let mut job = lifecycle("scheduled", "started");
                job["wakeup_source"] = json!(if cause == "job" {
                    "schedule_wakeup"
                } else {
                    "loop_wakeup"
                });
                heard(&mut h, job);
            }
            "stop" => h.cancel_session("s"),
            "stop-task" => h.stop_task("draft"),
            "new" => {
                let command = send(&mut h, 8);
                heard(&mut h, lifecycle(&command, "started"));
                heard(&mut h, hook("lever-prompt", "UserPromptSubmit", "new"));
                heard(&mut h, finish(&command, json!([]))[1].clone());
            }
            "queued" => h.revoke_background_request(None),
            "other-mode" | "unknown-mode" => {
                let mode = if cause == "other-mode" {
                    "bypassPermissions"
                } else {
                    "unknown"
                };
                heard(
                    &mut h,
                    json!({"type":"system","subtype":"status","session_id":"s","permissionMode":mode}),
                );
            }
            _ => h.caller.initialize("s", true, Some("2.1.358")),
        }
        assert!(!try_report(&mut h), "{cause}");
    }
}

#[test]
fn reports_are_separate_one_use_prompts_even_when_a_second_task_finishes_during_the_first() {
    let (mut h, command) = person();
    for event in launch(false, "one", "run1", "bash")
        .into_iter()
        .chain(launch(true, "two", "run2", "agent"))
    {
        heard(&mut h, event);
    }
    let tasks =
        json!([{"id":"one","type":"shell","status":"running"},{"id":"two","type":"subagent","status":"running"}]);
    for event in finish(&command, tasks) {
        heard(&mut h, event);
    }
    let [notice, submit, begin] = report("one", "run1", "bash", "next");
    heard(&mut h, notice);
    heard(&mut h, submit);
    let events = heard(&mut h, begin);
    let [
        HarnessEvent::OwnTurnBegan {
            source: OwnTurnSource::Report { turn: 7, reference },
            ..
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}")
    };
    for event in calling("read", "next") {
        heard(&mut h, event);
    }
    assert!(claim(&mut h, "read"));
    let [notice, submit, begin] = report("two", "run2", "agent", "last");
    heard(&mut h, notice);
    let result = |run: &str| {
        json!({"type":"result","session_id":"s","subtype":"success","is_error":false,
        "origin":{"kind":"task-notification","producer":"session-task","runId":run}})
    };
    heard(&mut h, result("run1"));
    assert!(!h.task_call_current("s", "read"));
    heard(&mut h, submit);
    let events = heard(&mut h, begin);
    assert!(matches!(
        events.as_slice(),
        [HarnessEvent::OwnTurnBegan {
            source: OwnTurnSource::Report { turn: 7, reference: other }, ..
        }] if other != reference
    ));
    for event in calling("another", "last") {
        heard(&mut h, event);
    }
    assert!(claim(&mut h, "another"));
    heard(&mut h, result("run2"));
    for event in report("one", "run1", "bash", "again")
        .into_iter()
        .chain(calling("replayed", "again"))
    {
        heard(&mut h, event);
    }
    assert!(!claim(&mut h, "replayed"));
}

#[test]
fn neither_a_replayed_report_prompt_nor_a_conflicting_result_can_release_the_next_report() {
    for change in ["prompt", "run", "producer", "job", "replay"] {
        let (mut h, command) = person();
        let tasks =
            json!([{"id":"draft","type":"shell","status":"running"},{"id":"two","type":"subagent","status":"running"}]);
        for event in launch(false, "draft", "run", "bash")
            .into_iter()
            .chain(launch(true, "two", "run2", "agent"))
            .chain(finish(&command, tasks))
        {
            heard(&mut h, event);
        }
        assert!(try_report(&mut h));
        let mut result = json!({"type":"result","session_id":"s","subtype":"success","is_error":false,
            "origin":{"kind":"task-notification","producer":"session-task","runId":"run"}});
        let mut prompt = "last";
        match change {
            "prompt" => prompt = "next",
            "run" => result["origin"]["runId"] = json!("run2"),
            "producer" => result["origin"]["producer"] = json!("other"),
            "job" => result["wakeup_source"] = json!("loop_wakeup"),
            "replay" => result["isReplay"] = json!(true),
            _ => unreachable!(),
        }
        heard(&mut h, result);
        for event in report("two", "run2", "agent", prompt)
            .into_iter()
            .chain(calling("last", prompt))
        {
            heard(&mut h, event);
        }
        assert!(!claim(&mut h, "last"), "{change}");
    }
}

#[test]
fn another_submission_on_a_live_report_requires_a_distinct_verified_completion() {
    for cause in ["joined", "replayed", "unrelated", "different-prompt"] {
        let (mut h, command) = person();
        let tasks = json!([{"id":"one","type":"subagent","status":"running"},{"id":"two","type":"subagent","status":"running"}]);
        for event in launch(true, "one", "run1", "first-agent")
            .into_iter()
            .chain(launch(true, "two", "run2", "second-agent"))
            .chain(finish(&command, tasks))
        {
            heard(&mut h, event);
        }
        let [first, original, begin] = report("one", "run1", "first-agent", "next");
        let [second, mut submit, _] = report("two", "run2", "second-agent", "next");
        heard(&mut h, first);
        heard(&mut h, original.clone());
        heard(&mut h, second);
        heard(&mut h, begin);
        match cause {
            "replayed" => submit = original,
            "unrelated" => submit["request"]["input"]["prompt"] = json!("Other work"),
            "different-prompt" => submit["request"]["input"]["prompt_id"] = json!("other"),
            _ => {}
        }
        heard(&mut h, submit);
        for event in calling("read", "next") {
            heard(&mut h, event);
        }
        assert_eq!(claim(&mut h, "read"), cause == "joined", "{cause}");
    }
}

#[test]
fn ending_or_superseding_a_report_retires_even_a_claimed_call() {
    for stop in [true, false] {
        let mut h = waiting();
        assert!(try_report(&mut h));
        if stop {
            h.cancel_session("s");
        } else {
            send(&mut h, 8);
        }
        assert!(!h.task_call_current("s", "read"));
        assert!(h.reporting_request().is_none());
    }
}

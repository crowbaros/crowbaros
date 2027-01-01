use super::{idle_claude, init, lifecycle, send};
use crate::claude::ClaudeHarness;
use crate::harness::{Harness, HarnessEvent, OwnTurnSource, TurnOutcome};
use jiff::Timestamp;
use proptest::prelude::*;
use serde_json::{Value, json};

fn heard(h: &mut ClaudeHarness, message: Value) -> Vec<HarnessEvent> {
    let mut events = Vec::new();
    h.handle_checked_message(message, &mut events, &|_| Ok(()));
    events
}

fn creating(id: &str, prompt: &str) -> Value {
    json!({"type":"assistant","session_id":"s","parent_tool_use_id":null,
        "message":{"role":"assistant","content":[{"type":"tool_use","name":"CronCreate","id":id,
            "input":{"prompt":prompt,"cron":"0 7 * * *"}}]}})
}

fn result(id: &str, data: Value) -> Value {
    json!({"type":"user","session_id":"s","parent_tool_use_id":null,"tool_use_result":data,
        "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":"Done."}]}})
}

fn job(id: &str, next: i64) -> Value {
    json!({"id":id,"nextFireAt":next,"durable":false,"recurring":false,"humanSchedule":"Once at 7:00 AM"})
}

fn hook(id: &str, event: &str, prompt: &str, jobs: Value) -> Value {
    let callback = if event == "Stop" {
        "lever-schedule-stop"
    } else {
        "lever-prompt"
    };
    json!({"type":"control_request","request_id":format!("hook-{id}-{event}"),"request":{
        "subtype":"hook_callback","callback_id":callback,"input":{"session_id":"s",
        "hook_event_name":event,"prompt_id":id,"prompt":prompt,"session_crons":jobs}}})
}

fn delivering(h: &mut ClaudeHarness, id: &str, prompt: &str) {
    let mut start = lifecycle(id, "started");
    start["wakeup_source"] = json!("schedule_wakeup");
    heard(h, start);
    heard(h, hook(id, "UserPromptSubmit", prompt, Value::Null));
}

fn other(mut message: Value, n: u8) -> Value {
    match n {
        0 => {}
        1 => message["session_id"] = json!("someone-else"),
        2 => message["parent_tool_use_id"] = json!("parent"),
        3 => message["isReplay"] = json!(true),
        4 => message["agent_id"] = json!("helper"),
        5 => message["agentId"] = json!("helper"),
        6 => message["parentToolUseId"] = json!("parent"),
        7 => message["message"]["role"] = json!("system"),
        8 => message["message"]["is_replay"] = json!(true),
        _ => {
            message.as_object_mut().unwrap().remove("parent_tool_use_id");
        }
    }
    message
}

proptest! {
    #[test]
    fn only_an_owned_successful_result_can_hold_a_slot(
        request in prop_oneof![3=>Just(0u8), 1=>1..=9u8],
        reply in prop_oneof![3=>Just(0u8), 1=>1..=9u8],
        durable in prop_oneof![2=>Just(Some(false)), 1=>Just(Some(true)), 1=>Just(None)],
        success in any::<bool>(),
        same_id in any::<bool>(),
        prompt in "[a-zA-Z ]{2,50}",
    ) {
        let mut h=idle_claude();
        send(&mut h,1);
        let call=other(creating("call",&prompt),request);
        heard(&mut h,call.clone());
        prop_assert!(h.session_wait().is_none());
        let mut data=job("abcd1234",Timestamp::now().as_millisecond()+500_000);
        data["durable"]=json!(durable);
        let mut message=other(result(if same_id{"call"}else{"other"},data),reply);
        message["message"]["content"][0]["is_error"]=json!(!success);
        heard(&mut h,message.clone());
        let accepted=request==0 && reply==0 && same_id && success && durable==Some(false) && !prompt.trim().is_empty();
        let wait=h.session_wait();
        prop_assert_eq!(wait.is_some(),accepted);
        heard(&mut h,call);
        heard(&mut h,message);
        prop_assert_eq!(h.session_wait(),wait);
    }
}

#[test]
fn a_delivery_matches_the_full_prompt_even_if_the_visible_notes_are_identical() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    let prefix = "draft ".repeat(48);
    for (id, suffix, at) in [("a", "one", now - 5500), ("b", "two", now - 1000)] {
        heard(&mut h, creating(id, &format!("{prefix}{suffix}")));
        heard(&mut h, result(id, job(id, at)));
    }
    let both = h.session_wait().unwrap();
    assert_eq!(both.what, "2 Claude Code jobs");
    delivering(&mut h, "command", &format!("{prefix}two"));
    let left = h.session_wait().unwrap();
    assert_ne!(left.wait, both.wait);
    assert_eq!(left.what, "Claude Code job");
    assert_eq!(left.next, Some((now - 5500) / 1000));
    delivering(&mut h, "command", &format!("{prefix}one"));
    assert_eq!(h.session_wait().unwrap(), left);
    delivering(&mut h, "another", &format!("{prefix}one"));
    assert!(h.session_wait().is_none() && h.scheduled_session().is_none());
}

#[test]
fn a_repeat_uses_native_times_after_firing_and_expires_without_guessing_the_next_time() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    let mut data = job("a", now);
    data["recurring"] = json!(true);
    data["maxAgeMs"] = json!(45_000);
    data["humanSchedule"] = json!("Every minute");
    heard(&mut h, creating("c", "Draft"));
    heard(&mut h, result("c", data));
    let first = h.session_wait().unwrap();
    delivering(&mut h, "scheduled", "Draft");
    let fired = h.session_wait().unwrap();
    assert_eq!(fired.wait, first.wait);
    assert_eq!(fired.turns, 1);
    assert_eq!(fired.next, None);
    let refreshed =
        json!([{"id":"a","schedule":"* * * * *","recurring":true,"prompt":"Draft","next_fire_at":now+32001}]);
    assert!(h.next_timeout().is_none());
    heard(&mut h, hook("older", "Stop", "", refreshed.clone()));
    assert_eq!(h.session_wait().unwrap(), fired);
    heard(&mut h, hook("scheduled", "Stop", "", refreshed));
    let latest = h.session_wait().unwrap();
    assert_eq!(latest.next, Some((now + 32001) / 1000));
    assert_eq!(latest.wait, first.wait);
    h.schedule.expire(now + 46000);
    assert!(h.session_wait().is_none());
    assert!(h.next_timeout().is_none());
}

#[test]
fn a_late_or_unrelated_notice_cannot_relabel_a_subagent_turn() {
    let mut h = idle_claude();
    let mut start = lifecycle("cron", "started");
    start["wakeup_source"] = json!("schedule_wakeup");
    start["session_id"] = json!("other");
    heard(&mut h, start);
    assert!(matches!(
        heard(&mut h, init()).as_slice(),
        [HarnessEvent::OwnTurnBegan { message, source: OwnTurnSource::Callback, .. }] if message.is_empty()
    ));
}

#[test]
fn an_owned_scheduled_delivery_identifies_the_turn_even_without_a_pending_job() {
    let mut h = idle_claude();
    delivering(&mut h, "scheduled", "Check the index");
    assert!(h.session_wait().is_none());
    assert!(matches!(
        heard(&mut h, init()).as_slice(),
        [HarnessEvent::OwnTurnBegan { message, source: OwnTurnSource::Scheduled, .. }]
            if message == "Claude Code started a scheduled turn"
    ));
}

#[test]
fn sensitive_and_shared_text_is_absent_from_the_note_and_still_matches_delivery() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let text = "Read a <shared-clipboard>private clip</shared-clipboard> later with personal token";
    heard(&mut h, creating("test", text));
    heard(&mut h, result("test", job("native", Timestamp::now().as_millisecond())));
    h.schedule_recorded(&|s| !s.contains("personal token"));
    let shown = h.session_wait().unwrap();
    let note = &shown.jobs[0].label;
    assert!(!note.contains("private clip") && !note.contains("personal token"));
    delivering(&mut h, "due", text);
    assert!(h.session_wait().is_none());
}

fn tool(id: &str, name: &str, input: Value) -> Value {
    let mut message = creating(id, "Unused");
    let block = &mut message["message"]["content"][0];
    block["name"] = json!(name);
    block["input"] = input;
    message
}

#[test]
fn a_timer_needs_the_observed_call_and_arguments_on_the_current_turn() {
    let input = json!({"on":"time","in_minutes":30,"note":"Check the draft."});
    let timer = |id: &str| tool(id, "mcp__crowbar__set_wait", input.clone());
    let owner = |h: &ClaudeHarness, id: Option<&str>, args: &Value| {
        h.request_call_session("t", id, "set_wait", args).map(str::to_owned)
    };
    let mut h = idle_claude();
    send(&mut h, 1);
    assert_eq!(owner(&h, Some("call"), &input), None);
    heard(&mut h, timer("call"));
    assert_eq!(owner(&h, Some("call"), &input).as_deref(), Some("s"));
    assert_eq!(owner(&h, None, &input), None);
    let mut changed = input.clone();
    changed["in_minutes"] = json!(90);
    assert_eq!(owner(&h, Some("call"), &changed), None);
    heard(&mut h, result("call", Value::Null));
    assert_eq!(owner(&h, Some("call"), &input), None);
    heard(&mut h, timer("call"));
    assert_eq!(owner(&h, Some("call"), &input), None);
    for n in 1..=9 {
        let id = format!("other-{n}");
        heard(&mut h, other(timer(&id), n));
        assert_eq!(owner(&h, Some(&id), &input), None, "{n}");
    }
}

#[test]
fn a_helper_call_has_its_own_session_after_the_main_turn_ends() {
    let mut h = idle_claude();
    heard(
        &mut h,
        json!({"type":"system","subtype":"task_started","task_id":"helper","tool_use_id":"launch",
            "task_type":"local_agent","is_backgrounded":true}),
    );
    let args = json!({"on":"time","at":"07:00","note":"Check the draft."});
    let helper = |id: &str| {
        let mut call = tool(id, "mcp__crowbar__set_wait", args.clone());
        call["parent_tool_use_id"] = json!("launch");
        call
    };
    let owner = |h: &ClaudeHarness, id: &str| {
        h.request_call_session("t", Some(id), "set_wait", &args)
            .map(str::to_owned)
    };
    heard(&mut h, init());
    heard(&mut h, tool("main", "mcp__crowbar__set_wait", args.clone()));
    heard(&mut h, helper("pending"));
    assert_eq!(owner(&h, "main").as_deref(), Some("s"));
    assert_eq!(owner(&h, "pending").as_deref(), Some("helper"));
    heard(&mut h, super::reported("success"));
    assert_eq!(owner(&h, "pending").as_deref(), Some("helper"));
    heard(&mut h, helper("later"));
    assert_eq!(owner(&h, "later").as_deref(), Some("helper"));
    let ask = json!({"type":"control_request","request_id":"permission","request":{
        "subtype":"can_use_tool","tool_name":"mcp__crowbar__set_wait","input":args,
        "tool_use_id":"later","agent_id":"helper"
    }});
    assert!(matches!(
        heard(&mut h, ask).as_slice(),
        [HarnessEvent::PermissionRequested { harness_subagent_id: Some(id), .. }] if id == "helper"
    ));
    send(&mut h, 2);
    assert_eq!(owner(&h, "main"), None);
    assert_eq!(owner(&h, "pending").as_deref(), Some("helper"));
    let mut done = result("pending", Value::Null);
    done["parent_tool_use_id"] = json!("launch");
    heard(&mut h, done);
    assert_eq!(owner(&h, "pending"), None);
    assert_eq!(owner(&h, "later").as_deref(), Some("helper"));
    heard(
        &mut h,
        json!({"type":"system","subtype":"task_notification","task_id":"helper","tool_use_id":"launch",
            "status":"completed"}),
    );
    assert_eq!(owner(&h, "later"), None);
}

#[test]
fn a_recurring_job_stays_pending_until_its_last_scheduled_turn() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    let mut data = job("a", now + 300_000);
    data["recurring"] = json!(true);
    data["maxAgeMs"] = json!(45_000);
    heard(&mut h, creating("c", "Draft"));
    heard(&mut h, result("c", data));
    let first = h.session_wait().unwrap();
    assert_eq!(first.jobs[0].ends, first.jobs[0].next);
    h.schedule.expire(now + 46_000);
    assert_eq!(h.session_wait().as_ref().map(|w| &w.wait), Some(&first.wait));
    assert!(h.scheduled_session().is_some());
    assert!(h.next_timeout().is_none());
    let mut start = lifecycle("last", "started");
    start["wakeup_source"] = json!("schedule_wakeup");
    heard(&mut h, start);
    h.schedule.hook(
        "t",
        &hook("last", "UserPromptSubmit", "Draft", Value::Null)["request"],
        now + 300_000,
    );
    assert!(h.session_wait().is_none() && h.scheduled_session().is_none());
}

#[test]
fn a_turn_can_cross_the_age_limit_before_the_next_run_is_known() {
    for delay in [Some(47_000), Some(46_500), Some(90_000), None] {
        let mut h = idle_claude();
        send(&mut h, 1);
        let now = Timestamp::now().as_millisecond();
        let mut data = job("a", now);
        data["recurring"] = json!(true);
        data["maxAgeMs"] = json!(45_000);
        heard(&mut h, creating("c", "Draft"));
        heard(&mut h, result("c", data));
        let first = h.session_wait().unwrap();
        delivering(&mut h, "scheduled", "Draft");
        assert!(h.next_timeout().is_none());
        h.schedule.expire(now + 46_000);
        assert_eq!(h.session_wait().unwrap().wait, first.wait);
        let next = delay.map(|ms| now + ms);
        let jobs = if let Some(next) = next {
            json!([{"id":"a","schedule":"* * * * *","recurring":true,"prompt":"Draft","next_fire_at":next}])
        } else {
            json!([])
        };
        h.schedule
            .hook("t", &hook("scheduled", "Stop", "", jobs)["request"], now + 47_000);
        h.schedule.expire(now + 48_000);
        assert_eq!(h.session_wait().as_ref().and_then(|w| w.next), next.map(|ms| ms / 1000));
        assert_eq!(h.scheduled_session().is_some(), next.is_some());
        if let Some(next) = next {
            assert_eq!(h.session_wait().unwrap().wait, first.wait);
            assert!(h.next_timeout().is_none());
            let at = next.max(now + 48_000);
            h.schedule.hook(
                "t",
                &hook("last", "UserPromptSubmit", "Draft with notice", Value::Null)["request"],
                at,
            );
            h.schedule
                .hook("t", &hook("last", "Stop", "", json!([]))["request"], at);
            assert!(h.session_wait().is_none() && h.scheduled_session().is_none());
        }
    }
}

#[test]
fn the_last_turn_can_include_a_notice_that_the_job_ended() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    let mut data = job("a", now + 60_000);
    data["recurring"] = json!(true);
    data["maxAgeMs"] = json!(45_000);
    heard(&mut h, creating("c", "Draft"));
    heard(&mut h, result("c", data.clone()));
    let first = h.session_wait().unwrap();
    let prompt = "Draft\nRecurring job \"a\" (cron \"0 7 * * *\") has had its last run, just now, and is deleted.";
    let at = now + 61_000;
    let mut report = |id: &str, jobs: Value, time: i64| {
        let mut start = lifecycle(id, "started");
        start["wakeup_source"] = json!("schedule_wakeup");
        heard(&mut h, start);
        h.schedule
            .hook("t", &hook(id, "UserPromptSubmit", prompt, Value::Null)["request"], time);
        h.schedule
            .hook("t", &hook("unrelated", "Stop", "", json!([]))["request"], time);
        assert_eq!(h.session_wait().as_ref().map(|w| &w.wait), Some(&first.wait));
        h.schedule.hook("t", &hook(id, "Stop", "", jobs)["request"], time);
        h.session_wait()
    };
    assert!(report("early", json!([]), now + 50_000).is_some());
    assert!(report("missing", Value::Null, at).is_some());
    assert!(report("invalid", json!([{}, {}]), at).is_some());
    assert!(report("incomplete", json!([{"id":"other"}]), at).is_some());
    assert!(report("listed", json!([data]), at).is_some());
    assert!(report("last", json!([]), at).is_none());
    assert!(h.scheduled_session().is_none());
}

#[test]
fn the_end_of_a_job_keeps_other_jobs_and_invalidates_the_old_stop() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    for (id, next, age) in [
        ("last", 60_000, 45_000),
        ("future", 90_000, 45_000),
        ("active", 60_000, 100_000),
        ("once", 60_000, 0),
    ] {
        let mut data = job(id, now + next);
        data["recurring"] = json!(age != 0);
        data["maxAgeMs"] = json!(age);
        heard(&mut h, creating(id, id));
        heard(&mut h, result(id, data));
    }
    let original = h.session_wait().unwrap();
    assert_eq!(original.jobs.len(), 4);
    let at = now + 61_000;
    h.schedule.hook(
        "t",
        &hook("final", "UserPromptSubmit", "last with notice", Value::Null)["request"],
        at,
    );
    h.schedule
        .hook("t", &hook("final", "Stop", "", json!([]))["request"], at);
    let rest = h.session_wait().unwrap();
    assert_ne!(rest.wait, original.wait);
    assert_eq!(rest.jobs.len(), 3);
    assert_eq!(h.scheduled_session(), Some("s"));
}

#[test]
fn the_self_paced_loop_consumes_its_expanded_wakeup() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    heard(
        &mut h,
        tool(
            "wake",
            "ScheduleWakeup",
            json!({
                "delaySeconds":60,"reason":"Check the draft.","prompt":"<<autonomous-loop-dynamic>>"
            }),
        ),
    );
    heard(&mut h, result("wake", json!({"scheduledFor":now})));
    h.schedule_recorded(&|_| true);
    let first = h.session_wait().unwrap();
    for (id, time) in [("earlier", now - 1), ("due", now)] {
        let mut start = lifecycle(id, "started");
        start["wakeup_source"] = json!("loop_wakeup");
        start["scheduled_for"] = json!(time);
        heard(&mut h, start);
        heard(
            &mut h,
            hook(
                id,
                "UserPromptSubmit",
                "Check the draft, then decide whether to continue.",
                Value::Null,
            ),
        );
        assert_eq!(h.scheduling(), time != now);
    }
    assert!(h.session_wait().is_none());
    assert!(!first.jobs[0].label.contains("<<autonomous-loop-dynamic>>"));
}

fn schedule_hook(id: &str, name: &str, args: &Value) -> Value {
    json!({
        "type":"control_request","request_id":id,
        "request":{"subtype":"hook_callback","callback_id":"lever-schedule","tool_use_id":id,
            "input":{"session_id":"s","hook_event_name":"PreToolUse","tool_use_id":id,
                     "tool_name": name,"tool_input":args}}
    })
}

#[test]
fn a_refused_creation_never_releases_a_hook_or_accepts_a_late_success() {
    let next = Timestamp::now().as_millisecond() + 300_000;
    for (name, args, data) in [
        (
            "CronCreate",
            json!({"prompt":"Draft","cron":"12 8 * * *"}),
            job("a", next),
        ),
        (
            "ScheduleWakeup",
            json!({"prompt":"Draft","delaySeconds":90}),
            json!({"scheduledFor":next}),
        ),
    ] {
        for split in [false, true] {
            for allowed_at_first in [false, true] {
                let mut h = idle_claude();
                send(&mut h, 7);
                let mut events = Vec::new();
                let refuse = |turn| {
                    assert_eq!(turn, 7);
                    Err("Cannot check who requested this schedule.".into())
                };
                if allowed_at_first {
                    heard(&mut h, tool("call", name, args.clone()));
                } else {
                    h.handle_checked_message(tool("call", name, args.clone()), &mut events, &refuse);
                }
                assert_eq!(
                    h.scheduled_session().is_some(),
                    allowed_at_first && name == "CronCreate"
                );
                assert_eq!(h.scheduling(), allowed_at_first);
                if split {
                    h.schedule_recorded(&|_| true);
                }
                h.handle_checked_message(schedule_hook("call", name, &args), &mut events, &refuse);
                assert!(h.schedule.hooks.is_empty());
                assert!(h.scheduled_session().is_none() && !h.scheduling());
                heard(&mut h, result("call", data.clone()));
                assert!(h.session_wait().is_none());
            }
        }
    }
}

#[test]
fn a_native_turn_needs_an_owner_before_suggesting_a_saved_schedule() {
    let mut h = idle_claude();
    heard(&mut h, init());
    let args = json!({"prompt":"Draft","cron":"12 8 * * *","durable":true});
    let personal = |turn| {
        assert_eq!(turn, 8);
        Ok(())
    };
    let delegate = |turn| {
        assert_eq!(turn, 8);
        Err("Cannot schedule.".into())
    };
    assert!(h.check_schedule("CronCreate", &args, &personal).is_err());
    h.own_turn_recorded(8);
    assert_eq!(
        h.check_schedule("CronCreate", &args, &delegate).unwrap_err(),
        "Cannot schedule."
    );
    assert_eq!(
        h.check_schedule("CronCreate", &args, &personal).unwrap_err(),
        "Project jobs can run in other threads. Use set_wait for reminders and anything that must outlast a restart."
    );
    h.retiring_after_move();
    assert_eq!(
        h.check_schedule("CronCreate", &args, &delegate).unwrap_err(),
        "Cannot schedule."
    );
    assert_eq!(
        h.check_schedule("CronCreate", &args, &personal).unwrap_err(),
        "This session ends after the project move. Use set_wait for work that should continue."
    );
}

#[test]
fn a_turn_that_cannot_schedule_can_still_cancel_jobs() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let next = Timestamp::now().as_millisecond() + 300_000;
    heard(&mut h, creating("create", "Draft"));
    heard(&mut h, result("create", job("a", next)));
    heard(&mut h, tool("wake", "ScheduleWakeup", json!({"prompt":"Draft"})));
    heard(&mut h, result("wake", json!({"scheduledFor":next})));
    assert_eq!(h.session_wait().unwrap().jobs.len(), 2);
    let cancel = json!({"stop":true});
    for msg in [
        tool("delete", "CronDelete", json!({"id":"a"})),
        result("delete", json!({"id":"a"})),
        tool("stop", "ScheduleWakeup", cancel.clone()),
        schedule_hook("stop", "ScheduleWakeup", &cancel),
    ] {
        h.handle_checked_message(msg, &mut Vec::new(), &|_| panic!("cancelling a job"));
    }
    assert_eq!(h.schedule.hooks, ["stop"]);
    assert!(h.scheduled_session().is_none());
    h.schedule_recorded(&|_| true);
    heard(&mut h, result("stop", json!({"stopped":true,"cancelledWakeups":1})));
    assert!(h.session_wait().is_none());
}

#[test]
fn only_owned_schedule_requests_can_wait_for_acknowledgment() {
    for (name, args) in [
        ("CronCreate", json!({"prompt":"Draft","cron":"12 8 * * *"})),
        (
            "ScheduleWakeup",
            json!({"prompt":"Draft","delaySeconds":90,"reason":"Read again."}),
        ),
    ] {
        let mut h = idle_claude();
        send(&mut h, 1);
        let event = |id: &str| schedule_hook(id, name, &args);
        heard(&mut h, other(tool("child", name, args.clone()), 4));
        let mut unrelated = event("child");
        unrelated["request"]["input"]["agent_id"] = json!("helper");
        heard(&mut h, unrelated);
        assert!(h.schedule.hooks.is_empty(), "{name} from a helper");
        assert!(h.scheduled_session().is_none() && !h.scheduling());
        heard(&mut h, event("unknown"));
        assert!(h.schedule.hooks.is_empty(), "{name} without a matching call");
        heard(&mut h, tool("main", name, args.clone()));
        let mut wrong = event("main");
        wrong["request"]["input"]["session_id"] = json!("elsewhere");
        heard(&mut h, wrong);
        assert!(h.schedule.hooks.is_empty(), "{name} from another session");
        heard(&mut h, event("main"));
        assert_eq!(h.schedule.hooks, ["main"]);
        assert_eq!(h.scheduled_session().is_some(), name == "CronCreate");
        h.schedule_recorded(&|_| true);
        assert!(h.schedule.hooks.is_empty());
        assert!(h.scheduling() && h.session_wait().is_none());
        h.stop_requested = true;
        heard(&mut h, event("main"));
        assert!(h.schedule.hooks.is_empty(), "{name} after Stop");
        h.stop_requested = false;
        h.retiring_after_move();
        heard(&mut h, event("main"));
        assert!(h.schedule.hooks.is_empty(), "{name} after a project move");
    }
}

#[test]
fn a_wakeup_result_cannot_finish_an_unstarted_command() {
    for identity in ["other", "missing", "list", "conflict"] {
        let mut h = idle_claude();
        let command = send(&mut h, 2);
        let mut start = lifecycle("other", "started");
        start["wakeup_source"] = json!("loop_wakeup");
        start["scheduled_for"] = json!(Timestamp::now().as_millisecond());
        heard(&mut h, start);
        heard(&mut h, hook("other", "UserPromptSubmit", "Wake up", Value::Null));
        assert!(heard(&mut h, init()).is_empty());
        let mut result = json!({"type":"result","session_id":"s","subtype":"success","is_error":false});
        match identity {
            "other" => result["user_message_uuid"] = json!("other"),
            "list" => result["user_message_uuids"] = json!(["other"]),
            "conflict" => {
                result["user_message_uuid"] = json!(command);
                result["user_message_uuids"] = json!(["other"]);
            }
            _ => {}
        }
        let events = heard(&mut h, result);
        assert!(events.is_empty(), "{identity}: {events:?}");
        let events = heard(&mut h, lifecycle(&command, "refused"));
        assert!(
            matches!(events.as_slice(), [
                HarnessEvent::PromptFinished { turn: 2, outcome: TurnOutcome::Failed(failure), .. }
            ] if failure.prompt_refused),
            "{identity}: {events:?}"
        );
    }
}

#[test]
fn a_prompt_result_can_finish_without_a_start_event() {
    for identity in ["single", "list", "after-wakeup", "ordinary"] {
        let mut h = idle_claude();
        let command = send(&mut h, 2);
        let mut result = json!({"type":"result","session_id":"s","subtype":"success","is_error":false});
        if identity != "ordinary" {
            assert!(heard(&mut h, init()).is_empty());
            if identity == "after-wakeup" {
                assert!(heard(&mut h, result.clone()).is_empty());
            }
            if identity == "list" {
                result["user_message_uuids"] = json!([command]);
            } else {
                result["user_message_uuid"] = json!(command);
            }
        }
        let events = heard(&mut h, result);
        assert!(
            matches!(
                events.as_slice(),
                [HarnessEvent::PromptFinished {
                    turn: 2,
                    outcome: TurnOutcome::Done,
                    ..
                }]
            ),
            "{identity}: {events:?}"
        );
    }
}

#[test]
fn only_a_matching_wakeup_submission_can_end_the_replacement() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    let mut group = None;
    for (i, prompt) in ["Earlier", "Current"].into_iter().enumerate() {
        let id = format!("wake-{i}");
        heard(
            &mut h,
            tool(
                &id,
                "ScheduleWakeup",
                json!({"delaySeconds":60,"reason":"Read again.","prompt":prompt}),
            ),
        );
        heard(&mut h, result(&id, json!({"scheduledFor":now})));
        assert!(!h.session_wait().unwrap().jobs[0].label.contains(prompt));
        h.schedule_recorded(&|_| true);
        let wait = h.session_wait().unwrap();
        assert_eq!(wait.what, "Claude Code job");
        assert!(wait.jobs[0].label.contains(prompt));
        assert_ne!(group.as_ref(), Some(&wait.wait));
        group = Some(wait.wait.clone());
    }
    let current = h.session_wait();
    let notice = |id: &str, time: i64| {
        let mut start = lifecycle(id, "started");
        start["wakeup_source"] = json!("loop_wakeup");
        start["scheduled_for"] = json!(time);
        start
    };
    for (id, time, prompt) in [
        ("old", now, "Earlier"),
        ("early", now - 1000, "Current"),
        ("stale", now, "Current"),
    ] {
        heard(&mut h, notice(id, time));
        if id == "stale" {
            heard(&mut h, lifecycle(id, "cancelled"));
        }
        heard(&mut h, hook(id, "UserPromptSubmit", prompt, Value::Null));
        assert_eq!(h.session_wait(), current);
    }
    h.schedule.expire(now + 3600000);
    assert_eq!(h.session_wait(), current);
    heard(&mut h, notice("early-again", now - 1000));
    heard(&mut h, hook("early-again", "UserPromptSubmit", "Current", Value::Null));
    assert!(h.schedule.heading().is_none());
    heard(&mut h, notice("right", now));
    heard(
        &mut h,
        hook("different", "UserPromptSubmit", "Some other work", Value::Null),
    );
    assert_eq!(h.session_wait(), current);
    heard(&mut h, hook("right", "UserPromptSubmit", "Current", Value::Null));
    assert!(h.session_wait().is_none());
    assert!(!h.scheduling());
}

#[test]
fn a_late_result_cannot_schedule_another_prompt_or_overwrite_a_newer_wakeup() {
    let mut h = idle_claude();
    send(&mut h, 1);
    heard(&mut h, creating("pending", "First"));
    let now = Timestamp::now().as_millisecond();
    heard(&mut h, json!({"type":"result","session_id":"s","subtype":"success"}));
    send(&mut h, 2);
    heard(&mut h, result("pending", job("first", now + 30_000)));
    assert!(h.session_wait().is_none());
    for id in ["earlier", "latest"] {
        heard(
            &mut h,
            tool(id, "ScheduleWakeup", json!({"prompt":id,"delaySeconds":120})),
        );
    }
    heard(&mut h, result("latest", json!({"scheduledFor":now+120_000})));
    let latest = h.session_wait().unwrap();
    heard(&mut h, result("earlier", json!({"scheduledFor":now+150_000})));
    assert_eq!(h.session_wait().unwrap(), latest);
}

#[test]
fn lists_can_refresh_an_owned_job_but_cannot_claim_a_project_job_or_rewind() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    heard(&mut h, creating("create", "Draft"));
    heard(&mut h, result("create", job("native", now + 1_000)));
    let original = h.session_wait().unwrap();
    let listed = |id: &str, next: i64| json!({"id":id,"prompt":"Draft","nextFireAt":next,"durable":false});
    let project = json!({"id":"project","nextFireAt":now+3_000,"prompt":"Shared"});
    for (id, jobs, at) in [
        ("valid", json!([project, listed("native", now + 4_000)]), now + 4_000),
        (
            "duplicate",
            json!([listed("native", now + 5_000), listed("native", now + 6_000)]),
            now + 4_000,
        ),
        ("earlier", json!([listed("native", now + 2_000)]), now + 4_000),
        ("other", json!([listed("other", now + 7_000)]), now + 4_000),
    ] {
        heard(&mut h, tool(id, "CronList", json!({})));
        heard(&mut h, result(id, json!({"jobs":jobs})));
        let wait = h.session_wait().unwrap();
        assert_eq!(wait.wait, original.wait);
        assert_eq!(wait.next, Some(at / 1000));
        assert_eq!(wait.what, "Claude Code job");
    }
}

#[test]
fn missing_refused_and_invalid_tools_create_no_wait() {
    let mut h = idle_claude();
    send(&mut h, 1);
    for (id, input, output) in [
        ("missing", json!({"prompt":"Draft"}), job("a", 20)),
        (
            "project",
            json!({"prompt":"Draft","cron":"* * * * *","durable":true}),
            job("b", 20),
        ),
        (
            "malformed",
            json!({"prompt":"Draft","cron":"* * * * *"}),
            json!({"error":"Unknown tool"}),
        ),
        ("refused", json!({"prompt":"Draft","cron":"* * * * *"}), job("c", 20)),
    ] {
        heard(&mut h, tool(id, "CronCreate", input));
        let mut reply = result(id, output);
        reply["message"]["content"][0]["is_error"] = json!(id == "refused");
        heard(&mut h, reply);
        heard(&mut h, result(id, job("late", 20)));
        assert!(h.session_wait().is_none() && h.scheduled_session().is_none());
    }
}

#[test]
fn deleting_a_wakeup_only_ends_the_one_present_for_the_call() {
    let mut h = idle_claude();
    send(&mut h, 1);
    let now = Timestamp::now().as_millisecond();
    let wake = |h: &mut ClaudeHarness, id: &str| {
        heard(
            h,
            tool(id, "ScheduleWakeup", json!({"delaySeconds":120,"prompt":"Draft"})),
        );
        heard(h, result(id, json!({"scheduledFor":now+120_000})));
    };
    let delete = |id: &str| tool(id, "CronDelete", json!({"id":"aabbccdd"}));
    let ended = |id: &str| result(id, json!({"id":"aabbccdd","endedLoopWakeup":true}));
    heard(&mut h, creating("create", "Draft"));
    heard(&mut h, result("create", job("cron", now + 80_000)));
    wake(&mut h, "wake");
    heard(&mut h, delete("older"));
    wake(&mut h, "replacement");
    let both = h.session_wait().unwrap();
    heard(&mut h, ended("older"));
    heard(&mut h, delete("unknown"));
    heard(&mut h, result("unknown", json!({"id":"aabbccdd"})));
    assert_eq!(h.session_wait().unwrap(), both);
    heard(&mut h, delete("current"));
    heard(&mut h, ended("current"));
    let left = h.session_wait().unwrap();
    assert_ne!(left.wait, both.wait);
    assert_eq!(left.what, "Claude Code job");
    assert_eq!(left.next, Some((now + 80_000) / 1000));
    assert_eq!(h.scheduled_session(), Some("s"));
}

#[test]
fn a_new_native_turn_keeps_its_result_if_it_cannot_schedule() {
    for (owner, stopped, eof) in [
        (None, false, false),
        (Some(4), false, false),
        (Some(5), true, false),
        (None, false, true),
    ] {
        let mut h = idle_claude();
        let args = json!({"prompt":"Draft","cron":"12 8 * * *"});
        h.schedule.after_turn_change = vec![
            init(),
            tool("call", "CronCreate", args.clone()),
            schedule_hook("call", "CronCreate", &args),
            result("call", job("a", Timestamp::now().as_millisecond() + 300_000)),
            super::reported("success"),
        ];
        h.workflow_exit = eof.then(std::time::Instant::now);
        let mut events = h.read_with_schedule_check(&|_| panic!("unrecorded turn"));
        if !eof {
            assert!(matches!(events.as_slice(), [HarnessEvent::OwnTurnBegan { .. }]));
            assert!(h.has_pending_events());
            if let Some(turn) = owner {
                h.own_turn_recorded(turn);
            }
            if stopped {
                h.stop_main_run(false);
            }
            events.extend(h.read_with_schedule_check(&|turn| {
                assert_eq!(turn, 4);
                Err("Stale turn.".into())
            }));
        }
        let expected = if stopped {
            TurnOutcome::Stopped
        } else {
            TurnOutcome::Done
        };
        assert!(
            matches!(events.last(), Some(HarnessEvent::OwnTurnFinished { outcome, .. }) if *outcome == expected),
            "{events:?}"
        );
        assert!(!h.has_pending_events());
        assert!(h.schedule.hooks.is_empty());
        assert!(h.scheduled_session().is_none() && !h.scheduling());
    }
}

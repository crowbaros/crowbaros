use super::*;

#[test]
fn group_pause_keeps_a_nested_report_when_a_later_turn_stopped_before_pause() {
    earlier_nested_report(false);
}

#[test]
fn group_pause_keeps_a_nested_report_while_a_later_stop_is_unsaved() {
    earlier_nested_report(true);
}

fn earlier_nested_report(pending: bool) {
    let (mut plan, middle, child) = nested_after_crash();
    let stop = json!({"op":"stop","thread":middle,"turn":2});
    if pending {
        pause_during_command(&mut plan, &child, 1);
        hold_stop(&mut plan);
        assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
    } else {
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        plan.working.stops(&middle, 2);
        pause_during_command(&mut plan, &child, 1);
    }
    assert_eq!(plan.working.row_of(&middle, &child)["pause"]["inherited"], true);
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &child, 1);
    assert!(!plan.working.told_to_stop(&child));
    if pending {
        save_stop(&mut plan);
        plan.working.stops(&middle, 2);
    }
    assert_eq!(plan.working.row_of(&middle, &child)["pause"]["state"], "unsupported");
    plan.working.pair.harness.cover_requests_in(FULL);
    plan.working.pair.harness.push_event(permission(&child, 80));
    plan.rest();
    assert_eq!(approvals(&plan), 0);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 1);
    change(&mut plan, "stop-group");
    assert!(plan.working.told_to_stop(&child));
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 0);
}

#[test]
fn group_pause_a_later_stop_on_an_open_assignment_reaches_a_delayed_nested_report() {
    for pending in [false, true] {
        let (mut plan, middle, child) = stop::open_reply();
        pause_during_command(&mut plan, &child, 1);
        assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
        change(&mut plan, "resume-group");
        assert_eq!(plan.row(0)["state"], "working");
        assert_eq!(plan.working.turn_state(&middle, 2), "working");
        let stop = json!({"op":"stop","thread":middle,"turn":2});
        if pending {
            hold_stop(&mut plan);
            assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
        } else {
            assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        }
        plan.working.pair.harness.take_calls();
        start_report(&mut plan, &child, 1);
        assert!(plan.working.told_to_stop(&child), "pending: {pending}");
        plan.working.stops(&child, 2);
        if pending {
            save_stop(&mut plan);
        }
    }
}

#[test]
fn group_pause_a_pending_stop_on_the_assigned_turn_reaches_its_own_report_only() {
    let (mut plan, middle, _) = nested_group();
    pause_during_command(&mut plan, &middle, 1);
    change(&mut plan, "resume-group");
    plan.working.follows_up(&middle, 2);
    assert_eq!(plan.row(0)["state"], "working");
    hold_stop(&mut plan);
    let stop = json!({"op":"stop","thread":middle,"turn":1});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &middle, 1);
    assert!(plan.working.told_to_stop(&middle));
    finish_report(&mut plan, &middle, 3, "stopped");
    save_stop(&mut plan);
    plan.working.finishes(&middle, 2);
    assert_eq!(plan.working.turn_state(&middle, 2), "done");
}

fn unpaused_command() -> (Plan, String) {
    let mut plan = Plan::new(
        FULL,
        "group",
        &[assign("fake"), assign("fake"), step("fake", "Summary", &[2])],
    );
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.open(1);
    finish_unpaused_command(&mut plan, &child, 1);
    assert_eq!(plan.row(0)["state"], "done");
    (plan, child)
}

fn finish_unpaused_command(plan: &mut Plan, child: &str, turn: u64) {
    plan.working.pair.harness.report_own_turns();
    let [_, command] = work_beside_a_turn(child);
    plan.working.pair.harness.push_events(command);
    plan.working.finishes(child, turn);
    plan.working.pair.harness.push_event(moved_command(child, "done"));
    plan.rest();
}

fn report_or_callback(plan: &mut Plan, child: &str, verified: bool) {
    if verified {
        start_report(plan, child, 1);
    } else {
        plan.working.pair.harness.push_event(HarnessEvent::OwnTurnBegan {
            thread_id: child.into(),
            message: String::new(),
            source: crowbar_lever::harness::OwnTurnSource::Callback,
        });
        plan.rest();
    }
}

#[test]
fn an_event_already_assigned_to_one_task_keeps_it_when_a_second_starts() {
    for verified in [true, false] {
        let (mut plan, child) = unpaused_command();
        report_or_callback(&mut plan, &child, verified);
        set_reminder(&mut plan, &child);
        assert_eq!(wait_owner(&plan).as_ref(), Some(&plan.ids[0]));
        finish_report(&mut plan, &child, 2, "done");
        let second = continue_in_new_group(&mut plan, &child, false);
        assert_ne!(plan.ids[0], second);
        assert!(plan.working.prompt_in(&child, 3).is_some());
        plan.working.finishes(&child, 3);
        plan.working.notify_wait(&child);
        assert!(plan.working.prompt_in(&child, 4).is_some());
        plan.working
            .wait_for_notification(&child, "Check the draft again.", true);
        assert_eq!(wait_owner(&plan).as_ref(), Some(&plan.ids[0]));
        let timer = plan.working.calls_tool(&child, "set_wait", time_waits()[2].clone());
        assert_eq!(timer["ok"], false, "{timer}");
    }
}

#[test]
fn an_event_wait_after_two_assignments_needs_a_verified_source() {
    for verified in [true, false] {
        let (mut plan, child) = unpaused_command();
        let second = continue_in_new_group(&mut plan, &child, false);
        assert_ne!(plan.ids[0], second);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        plan.working.finishes(&child, 2);
        report_or_callback(&mut plan, &child, verified);
        assert_eq!(plan.working.turn_state(&child, 3), "working");
        let event = json!({"on":"notification_arrived","app":child,"note":"Check the chapter.","repeat":true});
        let reply = plan.working.calls_tool(&child, "set_wait", event.clone());
        assert_eq!(reply["ok"], verified, "{reply}");
        assert_eq!(wait_owner(&plan).as_ref(), verified.then_some(&plan.ids[0]));
        let harness = waiting::wait_permission(&mut plan.working.pair, &child, 1, "set_wait", "Wait", &event);
        plan.working.pair.harness.require_bridge_confirmation();
        let bridge = plan.working.asks(&child, "set_wait", event);
        assert_eq!((harness, bridge.is_ok()), (verified, verified), "{bridge:?}");
    }
}

fn wait_owner(plan: &Plan) -> Option<String> {
    let sql = "SELECT (SELECT value FROM meta WHERE key GLOB 'wait_source:*')";
    plan.working.pair.db.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[test]
fn a_personal_job_can_schedule_again_after_a_nested_report() {
    use crowbar_lever::harness::OwnTurnSource;

    let report = |turn| OwnTurnSource::Report {
        turn,
        reference: format!("report-{turn}"),
    };
    for (source, personal) in [
        (OwnTurnSource::Callback, false),
        (report(1), false),
        (report(2), true),
        (report(3), false),
        (OwnTurnSource::Scheduled, true),
    ] {
        let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
        plan.working.pair.harness.report_own_turns();
        let middle = plan.child(0).unwrap();
        plan.working.opens(&middle, 1, MODEL);
        let (first, _) = plan.working.child_of(&middle, "index", &assign("fake"));
        plan.working.child_of(&middle, "second", &assign("fake"));
        plan.working.finishes(&middle, 1);
        plan.working.follows_up(&middle, 2);
        carry_report(&mut plan, &middle, &first);
        plan.working.finishes(&middle, 3);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "working");
        plan.working.pair.harness.push_event(HarnessEvent::OwnTurnBegan {
            thread_id: middle.clone(),
            message: "Check the index".into(),
            source: source.clone(),
        });
        plan.rest();
        assert_eq!(plan.working.turn_state(&middle, 4), "working");
        let reply = plan.working.calls_tool(&middle, "set_wait", time_waits()[0].clone());
        assert_eq!(reply["ok"], personal, "{source:?} {reply}");
        assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), i64::from(personal));
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
    }
}

#[test]
fn a_personal_report_can_schedule_before_or_during_an_assignment_continuation() {
    for resumed in [false, true] {
        let (plan, middle, child) = direct_turn_between_reports();
        check_personal_report(plan, &middle, &child, 2, resumed);
    }
}

#[test]
fn a_report_after_a_personal_desktop_answer_keeps_its_timer_and_event() {
    for resumed in [false, true] {
        let (mut plan, middle, child) = direct_turn_between_reports();
        decline_desktop_ask(&mut plan, &middle, 2);
        plan.working.finishes(&middle, 2);
        assert!(plan.working.prompt_in(&middle, 3).is_some());
        check_personal_report(plan, &middle, &child, 3, resumed);
    }
}

fn decline_desktop_ask(plan: &mut Plan, thread: &str, turn: u64) {
    park_desktop_ask(plan, thread).send(Answer::No).unwrap();
    let queued = format!("queued WHERE state='queued' AND return_from={turn}");
    plan.until("the desktop answer is queued", |p| p.working.pair.count(&queued) == 1);
}

fn desktop_answer_after_an_assignment(personal: bool) -> (Plan, String, u64) {
    let (mut plan, child) = unpaused_command();
    plan.working.follows_up(&child, 2);
    let answer = if personal {
        decline_desktop_ask(&mut plan, &child, 2);
        plan.working.finishes(&child, 2);
        3
    } else {
        plan.working.finishes(&child, 2);
        plan.working.pair.harness.push_event(HarnessEvent::OwnTurnBegan {
            thread_id: child.clone(),
            message: String::new(),
            source: crowbar_lever::harness::OwnTurnSource::Callback,
        });
        plan.rest();
        decline_desktop_ask(&mut plan, &child, 3);
        finish_report(&mut plan, &child, 3, "done");
        4
    };
    assert!(plan.working.prompt_in(&child, answer).is_some());
    (plan, child, answer)
}

#[test]
fn a_desktop_answer_cannot_give_a_callback_permission_to_schedule() {
    let (plan, child, answer) = desktop_answer_after_an_assignment(false);
    check_assignment_report(plan, &child, answer);
}

#[test]
fn a_nested_result_and_its_event_keep_the_origin_of_the_desktop_question() {
    for (personal, event) in [(true, false), (true, true), (false, false), (false, true)] {
        let (mut plan, child, answer) = desktop_answer_after_an_assignment(personal);
        let (nested, _) = plan.working.child_of(&child, "second", &assign("fake"));
        plan.working.finishes(&child, answer);
        plan.working.finishes(&nested, 1);
        assert!(plan.working.prompt_in(&child, answer + 1).is_some());
        if event {
            plan.working.wait_for_notification(&child, "Check the chapter.", true);
            plan.working.finishes(&child, answer + 1);
            plan.rest();
            plan = waiting::again(plan);
            assert_eq!(wait_owner(&plan).as_ref(), (!personal).then_some(&plan.ids[0]));
            plan.working.notify_wait(&child);
            plan.until("the notification starts a turn", |p| {
                p.working.pair.count("turns WHERE origin='wait'") == 1
            });
            plan.working.opens(&child, answer + 2, MODEL);
        }
        let reply = plan.working.calls_tool(&child, "set_wait", time_waits()[2].clone());
        assert_eq!(reply["ok"], personal, "{reply}");
        let plan = waiting::again(plan);
        assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), i64::from(personal));
    }
}

#[test]
fn retry_keeps_the_owner_of_a_desktop_answer() {
    check_retried_input(true, true);
    check_retried_input(false, true);
}

#[test]
fn retry_keeps_the_owner_of_an_event() {
    check_retried_input(true, false);
    check_retried_input(false, false);
}

fn check_retried_input(personal: bool, desktop: bool) {
    let (mut plan, child) = unpaused_command();
    if personal {
        plan.working.follows_up(&child, 2);
    } else {
        start_report(&mut plan, &child, 1);
    }
    if desktop {
        decline_desktop_ask(&mut plan, &child, 2);
    } else {
        set_reminder(&mut plan, &child);
    }
    if personal {
        plan.working.finishes(&child, 2);
    } else {
        finish_report(&mut plan, &child, 2, "done");
    }
    if !desktop {
        plan.working.notify_wait(&child);
    }
    assert!(plan.working.prompt_in(&child, 3).is_some());
    plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: child.clone(),
        turn: 3,
        outcome: TurnOutcome::Failed("Offline".into()),
    });
    plan.until("the answer or event fails", |p| {
        p.working.turn_state(&child, 3) == "failed"
    });
    let retry = json!({"op":"send","thread":child,"text":"","retry":{"turn":3,"repeat":true}});
    let sent = person(&mut plan.working.pair, &retry);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(plan.working.prompt_in(&child, 4).is_some());
    let timer = plan.working.calls_tool(&child, "set_wait", time_waits()[2].clone());
    assert_eq!(timer["ok"], personal, "{timer}");
    plan.working.wait_for_notification(&child, "Check the chapter.", true);
    let plan = waiting::again(plan);
    assert_eq!(wait_owner(&plan).as_ref(), (!personal).then_some(&plan.ids[0]));
    assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), i64::from(personal));
}

#[test]
fn a_continuing_assignments_desktop_answer_stays_with_its_task() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    carry_report(&mut plan, &middle, &child);
    decline_desktop_ask(&mut plan, &middle, 3);
    plan.working.finishes(&middle, 3);
    assert!(plan.working.prompt_in(&middle, 4).is_some());
    check_assignment_report(plan, &middle, 4);
}

#[test]
fn returning_held_results_keeps_the_interrupted_assignment_for_waits() {
    let (mut plan, middle, child) = nested_group();
    plan.working.breaks_off(&middle, 1);
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    let row = plan.working.row_of(&middle, &child);
    let recover = json!({"op":"recover-tasks","thread":middle,"group":row["group"],
        "revision":row["recovery"]["revision"],"action":{"kind":"return-results"}});
    let reply = by_person(&mut plan.working.pair, &recover);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let result = "turns WHERE origin='task-result' AND state='working'";
    plan.until("the held result starts a turn", |p| p.working.pair.count(result) == 1);
    plan.working.opens(&middle, 2, MODEL);
    check_assignment_report(plan, &middle, 2);
}

fn check_assignment_report(mut plan: Plan, child: &str, turn: u64) {
    let session = plan.working.turn_to(child);
    cannot_schedule(&mut plan.working, &session);
    finish_unpaused_command(&mut plan, child, turn);
    start_report(&mut plan, child, turn);
    cannot_schedule(&mut plan.working, &session);
    plan.working.wait_for_notification(child, "Check the chapter.", true);
    let plan = waiting::again(plan);
    assert_eq!(wait_owner(&plan).as_ref(), Some(&plan.ids[0]));
    assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), 0);
}

#[test]
fn releasing_a_desktop_answer_after_cancellation_does_not_let_the_assignment_schedule() {
    for report in [false, true] {
        let (mut plan, middle, child) = nested_group();
        let source = if report {
            finish_unpaused_command(&mut plan, &middle, 1);
            start_report(&mut plan, &middle, 1);
            2
        } else {
            1
        };
        decline_desktop_ask(&mut plan, &middle, source);
        let parent = plan.working.parent.clone();
        plan.working.cancels(&parent, &middle);
        if report {
            finish_report(&mut plan, &middle, source, "stopped");
        } else {
            plan.working.stops(&middle, source);
        }
        plan.working.stops(&child, 1);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "stopped");
        wake_reply_queue(&mut plan, &middle);
        assert!(plan.working.prompt_in(&middle, source + 1).is_some());
        let timer = plan.working.calls_tool(&middle, "set_wait", time_waits()[2].clone());
        assert_eq!(timer["ok"], false, "{report} {timer}");
        plan.working.finishes(&middle, source + 1);
        assert!(plan.working.prompt_in(&middle, source + 2).is_some());
        let personal = plan.working.calls_tool(&middle, "set_wait", time_waits()[2].clone());
        assert_eq!(personal["ok"], true, "{personal}");
        let plan = waiting::again(plan);
        assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), 1);
    }
}

#[test]
fn releasing_an_event_after_cancellation_keeps_who_requested_it() {
    for personal in [true, false] {
        let (mut plan, middle, child) = direct_turn_between_reports();
        if personal {
            set_reminder(&mut plan, &middle);
        }
        carry_report(&mut plan, &middle, &child);
        if !personal {
            set_reminder(&mut plan, &middle);
        }
        assert_eq!(wait_owner(&plan).as_ref(), (!personal).then_some(&plan.ids[0]));
        plan.working.finishes(&middle, 3);
        plan.rest();
        let parent = plan.working.parent.clone();
        plan.working.cancels_the("group", &parent, &middle);
        let sibling = plan.child(1).unwrap();
        plan.working.stops(&sibling, 1);
        plan.rest();
        assert_eq!(wait_owner(&plan), None);
        plan = waiting::again(plan);
        plan.working.notify_wait(&middle);
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &middle);
        open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
        assert!(plan.working.prompt_in(&middle, 4).is_some());
        let timer = plan.working.calls_tool(&middle, "set_wait", time_waits()[2].clone());
        assert_eq!(timer["ok"], personal, "{timer}");
        plan.working.wait_for_notification(&middle, "Check again.", true);
        assert_eq!(wait_owner(&plan), None);
        plan.working.finishes(&middle, 4);
        plan.rest();
        let pair = &mut plan.working.pair;
        notify(&mut pair.service, &mut pair.log, &middle);
        assert!(plan.working.prompt_in(&middle, 5).is_some());
        let next = plan.working.calls_tool(&middle, "set_wait", time_waits()[0].clone());
        assert_eq!(next["ok"], personal, "{next}");
        let plan = waiting::again(plan);
        assert_eq!(
            plan.working.pair.count("waits WHERE kind='time'"),
            2 * i64::from(personal)
        );
    }
}

#[test]
fn a_persons_queued_message_can_schedule_after_an_interrupted_assignment() {
    for paused in [false, true] {
        for restart in [false, true] {
            let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
            let child = plan.child(0).unwrap();
            plan.working.opens(&child, 1, MODEL);
            if paused {
                change(&mut plan, "pause-group");
                change(&mut plan, "resume-group");
            }
            queue(&mut plan, &child, "Remind me about chapter two in an hour.");
            if restart {
                plan = waiting::again(plan);
            } else {
                plan.working.pair.harness.mark_exited(&child);
            }
            plan.rest();
            assert_eq!(plan.row(0)["state"], "interrupted");
            let next = json!({"op":"send","thread":child,"text":"Go on."});
            let pair = &mut plan.working.pair;
            pair.service.handle_request(PERSON, false, false, &next, &mut pair.log);
            plan.rest();
            let pair = &mut plan.working.pair;
            drive_harness_start(&mut pair.service, &mut pair.log, &child);
            open_on(&mut plan.working, &child, &child, FULL, MODEL);
            assert!(plan.working.prompt_in(&child, 2).unwrap().contains("Remind me"));
            let links = "task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=2";
            assert_eq!(plan.working.pair.count(links), i64::from(paused));
            set_personal_reminder(&mut plan, &child);
            finish_unpaused_command(&mut plan, &child, 2);
            start_report(&mut plan, &child, 2);
            let reports = "turns WHERE origin='harness' AND state='working'";
            assert_eq!(plan.working.pair.count(reports), 1);
            set_reminder(&mut plan, &child);
            assert_eq!(wait_owner(&plan), None);
            let timer = plan.working.calls_tool(&child, "set_wait", time_waits()[2].clone());
            assert_eq!(timer["ok"], true, "{timer}");
            let plan = waiting::again(plan);
            assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), 2);
        }
    }
}

#[test]
fn a_report_from_a_personal_tasks_result_keeps_its_own_timer_and_events() {
    for resumed in [false, true] {
        let (mut plan, middle, child) = direct_turn_between_reports();
        let (personal, _) = plan.working.child_of(&middle, "second", &assign("fake"));
        plan.working.finishes(&middle, 2);
        plan.working.finishes(&personal, 1);
        assert!(plan.working.prompt_in(&middle, 3).is_some());
        assert_eq!(plan.working.pair.count("turns WHERE origin='task-result'"), 1);
        assert_eq!(plan.row(0)["child"]["turn"], 1);
        check_personal_report(plan, &middle, &child, 3, resumed);
    }
}

#[test]
fn a_personal_waits_report_keeps_its_timer_and_event_separate_from_the_assignment() {
    for clock in [false, true] {
        for resumed in [false, true] {
            let (mut plan, middle, child) = direct_turn_between_reports();
            if clock {
                set_personal_reminder(&mut plan, &middle);
            } else {
                set_reminder(&mut plan, &middle);
            }
            plan.working.finishes(&middle, 2);
            if clock {
                plan.working
                    .pair
                    .db
                    .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&middle])
                    .unwrap();
            } else {
                plan.working.notify_wait(&middle);
            }
            assert!(plan.working.prompt_in(&middle, 3).is_some());
            assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 1);
            assert_eq!(plan.working.pair.count("task_input_turns"), 0);
            check_personal_report(plan, &middle, &child, 3, resumed);
        }
    }
}

fn check_personal_report(mut plan: Plan, middle: &str, child: &str, source: u64, resumed: bool) {
    finish_unpaused_command(&mut plan, middle, source);
    let next = source + 1;
    if resumed {
        plan.working.finishes(child, 1);
        assert!(plan.working.prompt_in(middle, next).is_some());
        assert_eq!(plan.row(0)["child"]["turn"], next);
    }
    start_report(&mut plan, middle, source);
    let report = next + u64::from(resumed);
    assert_eq!(plan.working.turn_state(middle, report), "working");
    if resumed {
        assert_eq!(
            plan.working
                .pair
                .count(&format!("turns WHERE turn_number={next} AND resume_after={report}")),
            1
        );
    }
    set_personal_reminder(&mut plan, middle);
    plan.working.wait_for_notification(middle, "Check the chapter.", true);
    assert_eq!(plan.working.pair.count("waits WHERE kind='time'"), 1);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
}

#[test]
fn group_pause_a_later_parent_stop_leaves_an_unpaused_childs_report_alone() {
    use crowbar_protocol::lever::{GroupAction, TaskSummary};

    let (mut plan, child) = unpaused_command();
    let parent = plan.working.parent.clone();
    plan.end_parent(1);
    plan.working.follows_up(&parent, 2);
    plan.waits(2);
    let stop = json!({"op":"stop","thread":parent,"turn":2});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='suppressed'"), 1);
    assert_eq!(plan.row(2)["state"], "stopped");
    assert_eq!(plan.row(1)["state"], "working");
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &child, 1);
    assert!(!plan.working.told_to_stop(&child));
    let action = |plan: &mut Plan| {
        let tasks: Vec<TaskSummary> = (0..plan.ids.len())
            .map(|index| serde_json::from_value(plan.row(index)).unwrap())
            .collect();
        TaskSummary::group_action(&tasks)
    };
    assert_eq!(action(&mut plan), Some(GroupAction::Pause));
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "unsupported");
    assert_eq!(plan.row(1)["pause"]["state"], "unsupported");
    assert_eq!(action(&mut plan), Some(GroupAction::Resume));
    change(&mut plan, "resume-group");
    assert_eq!(plan.row(0)["pause"]["state"], "released");
    assert_eq!(plan.row(1)["pause"]["state"], "released");
    assert_eq!(plan.row(2)["state"], "stopped");
    assert_eq!(
        plan.working
            .pair
            .count("task_groups WHERE delivery='suppressed' AND report_only_stop"),
        1
    );
    plan.working.finishes(&child, 2);
    assert_eq!(plan.working.turn_state(&child, 2), "done");
    change(&mut plan, "stop-group");
    assert!(plan.working.told_to_stop(SESSIONS[1]));
    assert_eq!(action(&mut plan), None);
    assert_eq!(control(&mut plan, "pause-group")["code"], "refused");
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
}

#[test]
fn group_pause_group_stop_spares_a_personal_prompt_behind_an_earlier_report() {
    personal_prompt_behind_report(true, false);
}

#[test]
fn group_pause_parent_stop_spares_a_personal_prompt_behind_an_earlier_report() {
    personal_prompt_behind_report(false, false);
}

#[test]
fn group_pause_group_stop_keeps_personal_permission_after_stopping_the_reports_command() {
    personal_prompt_behind_report(true, true);
}

#[test]
fn group_pause_parent_stop_keeps_personal_permission_after_stopping_the_reports_command() {
    personal_prompt_behind_report(false, true);
}

fn finish_report(plan: &mut Plan, child: &str, turn: u64, state: &str) {
    plan.working.pair.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: child.into(),
        outcome: TurnOutcome::Done,
    });
    plan.rest();
    assert_eq!(plan.working.turn_state(child, turn), state);
}

fn stop_first_group(plan: &mut Plan, group: bool) {
    plan.working.pair.harness.take_calls();
    if group {
        change(plan, "stop-group");
    } else {
        let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    }
}

fn work_after_report(plan: &mut Plan, child: &str, turn: u64) {
    plan.working.pair.harness.push_event(permission(child, 81));
    plan.wake();
    assert_eq!(
        plan.working
            .pair
            .count(&format!("requests WHERE state='waiting' AND turn_number={turn}")),
        1
    );
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", child);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(plan), 1);
    let pair = &mut plan.working.pair;
    let request = ask_from_task_helper(&mut pair.service, &pair.harness, &mut pair.log, child);
    assert_eq!(
        pair.count(&format!("subagents WHERE state='working' AND turn_number={turn}")),
        1
    );
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    assert_eq!(person(pair, &answer)["reply"], "ok");
    assert!(!plan.working.told_to_stop("helper"));
    assert_eq!(approvals(plan), 2);
    plan.working.pair.harness.push_event(task_helper(child, "done"));
    plan.wake();
}

fn personal_prompt_behind_report(group: bool, command: bool) {
    for (paused, preparing) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut plan, child) = unpaused_command();
        if preparing {
            plan.working.pair.service.hold_comparisons_for_test(true);
            let message = json!({"op":"send","thread":child,"text":"Check the references."});
            assert_eq!(person(&mut plan.working.pair, &message)["turn"], 2);
        } else {
            plan.working.follows_up(&child, 2);
        }
        queue(&mut plan, &child, "Check the next chapter.");
        start_report(&mut plan, &child, 1);
        assert_eq!(plan.working.turn_state(&child, 3), "working");
        if command {
            plan.working.pair.harness.push_events([
                named_command(&child, "report-check", "working"),
                named_command(&child, "report-check", "background"),
            ]);
            plan.wake();
        }
        if preparing {
            plan.working.pair.service.hold_comparisons_for_test(false);
        }
        if paused {
            change(&mut plan, "pause-group");
        }
        stop_first_group(&mut plan, group);
        assert!(plan.working.told_to_stop(&child));
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        if command {
            assert_eq!(plan.working.pair.harness.take_stopped_commands(), ["report-check"]);
            plan.working
                .pair
                .harness
                .push_event(named_command(&child, "report-check", "done"));
        }
        finish_report(&mut plan, &child, 3, "stopped");
        if preparing {
            assert!(
                plan.working
                    .prompt_in(&child, 2)
                    .unwrap()
                    .contains("Check the references.")
            );
        }
        if command {
            work_after_report(&mut plan, &child, 2);
        }
        plan.working.finishes(&child, 2);
        assert_eq!(plan.working.turn_state(&child, 2), "done");
        assert!(
            plan.working
                .prompt_in(&child, 4)
                .unwrap()
                .contains("Check the next chapter.")
        );
        if command {
            plan.working.pair.harness.take_calls();
            start_report(&mut plan, &child, 2);
            assert!(!plan.working.told_to_stop(&child));
            finish_report(&mut plan, &child, 5, "done");
            assert_eq!(plan.working.turn_state(&child, 4), "working");
        }
    }
}

#[test]
fn group_pause_stopping_a_reports_helper_spares_the_assignment_behind_it() {
    another_assignment(true);
}

#[test]
fn group_pause_stopping_a_reports_helper_spares_the_next_assignment() {
    another_assignment(false);
}

fn report_helper(child: &str, state: &str) -> HarnessEvent {
    let mut event = task_helper(child, state);
    if let HarnessEvent::SubagentUpdated {
        harness_subagent_id, ..
    } = &mut event
    {
        *harness_subagent_id = "report-helper".into();
    }
    event
}

fn another_assignment(waiting: bool) {
    for group in [true, false] {
        let (mut plan, child) = unpaused_command();
        let parent = plan.working.parent.clone();
        plan.end_parent(1);
        plan.working.follows_up(&parent, 2);
        let (assigned, report) = if waiting { (2, 3) } else { (3, 2) };
        if waiting {
            continue_in_new_group(&mut plan, &child, false);
            assert!(plan.working.prompt_in(&child, assigned).is_some());
        }
        start_report(&mut plan, &child, 1);
        plan.working.pair.harness.push_event(report_helper(&child, "working"));
        plan.wake();
        change(&mut plan, "pause-group");
        stop_first_group(&mut plan, group);
        assert!(plan.working.told_to_stop("report-helper"));
        assert!(plan.working.told_to_stop(&child));
        plan.working.pair.harness.push_event(report_helper(&child, "stopped"));
        finish_report(&mut plan, &child, report, "stopped");
        if !waiting {
            continue_in_new_group(&mut plan, &child, false);
            assert!(plan.working.prompt_in(&child, assigned).is_some());
        }
        plan.working.pair.harness.take_calls();
        work_after_report(&mut plan, &child, assigned);
        start_report(&mut plan, &child, report);
        assert!(plan.working.told_to_stop(&child));
        finish_report(&mut plan, &child, 4, "stopped");
        plan.working.finishes(&child, assigned);
        assert_eq!(plan.working.turn_state(&child, assigned), "done");
        plan.working.pair.harness.take_calls();
        start_report(&mut plan, &child, assigned);
        assert!(!plan.working.told_to_stop(&child));
        finish_report(&mut plan, &child, 5, "done");
    }
}

fn after_manual_result() -> (Plan, String) {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    finish_unpaused_command(&mut plan, &child, 1);
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(plan.call("task_result", json!({"task":plan.ids[0]}))["ok"], true);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='manual'"), 1);
    (plan, child)
}

#[test]
fn group_pause_parent_stop_catches_a_report_after_the_parent_read_the_result() {
    let (mut plan, child) = after_manual_result();
    stop_report_with_helper(&mut plan, &child, 2, false);
    plan.working.pair.harness.take_calls();
    plan.working.pair.harness.cover_requests_in(FULL);
    start_report(&mut plan, &child, 2);
    plan.working.pair.harness.push_event(permission(&child, 82));
    plan.rest();
    assert_eq!(approvals(&plan), 0);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 0);
    assert!(plan.working.told_to_stop(&child));
    finish_report(&mut plan, &child, 3, "stopped");
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='manual'"), 1);
    assert_eq!(plan.row(0)["state"], "done");
}

#[test]
fn group_pause_parent_stop_keeps_both_assignments_stopped_after_the_child_is_reused() {
    let (mut plan, child) = after_manual_result();
    let parent = plan.working.parent.clone();
    let other = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    stop_report_with_helper(&mut plan, &child, 3, false);
    plan.working.stops(&child, 2);
    plan.working.stops(&parent, 1);
    plan.until("the later assignment stops", |p| {
        p.working.text("SELECT state FROM tasks WHERE id=?1", &other) == "stopped"
    });
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='manual'"), 1);
    plan.working.follows_up(&child, 4);
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &child, 3);
    assert!(plan.working.told_to_stop(&child));
    finish_report(&mut plan, &child, 5, "stopped");
    assert_eq!(plan.working.turn_state(&child, 4), "working");
    work_after_report(&mut plan, &child, 4);
    plan.working.finishes(&child, 4);
    assert_eq!(plan.working.turn_state(&child, 4), "done");
}

#[test]
fn group_pause_parent_stop_keeps_a_delivered_report_stopped_beside_a_desktop_reply() {
    let (mut plan, child) = desktop_reply_after_delivery();
    let parent = plan.working.parent.clone();
    plan.working.pair.harness.report_own_turns();
    stop_report_with_helper(&mut plan, &child, 3, false);
    plan.working.stops(&child, 2);
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    plan.working.follows_up(&child, 4);
    plan.working.pair.harness.take_calls();
    plan.working.pair.harness.cover_requests_in(FULL);
    late_report(&mut plan, &child);
    plan.working.pair.harness.push_event(permission(&child, 82));
    plan.rest();
    assert_eq!(approvals(&plan), 0);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 0);
    assert!(plan.working.told_to_stop(&child));
    finish_report(&mut plan, &child, 5, "stopped");
    assert_eq!(plan.working.turn_state(&parent, 2), "working");
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 1);
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(plan.working.turn_state(&child, 4), "working");
    plan.working.finishes(&child, 4);
    assert_eq!(plan.working.turn_state(&child, 4), "done");
}

#[test]
fn group_pause_parent_stop_keeps_a_nested_report_stopped_while_its_parent_reads_the_result() {
    let (mut plan, middle, child) = nested_group();
    let parent = plan.working.parent.clone();
    pause_during_command(&mut plan, &child, 1);
    plan.working.finishes(&middle, 1);
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 1);
    assert_eq!(plan.row(0)["state"], "working");
    stop_report_with_helper(&mut plan, &child, 2, false);
    assert!(plan.working.told_to_stop(&middle));
    plan.working.stops(&middle, 2);
    plan.working.stops(&parent, 1);
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
    personal_turn_beside_late_report(&mut plan, &child, "delivered");
}

#[test]
fn group_pause_stopping_the_parent_thread_keeps_a_delivered_report_stopped() {
    stop_delivered_report(|parent, _| json!({"op":"stop","thread":parent}));
}

#[test]
fn group_pause_stopping_the_child_thread_keeps_a_delivered_report_stopped() {
    stop_delivered_report(|_, child| json!({"op":"stop","thread":child}));
}

#[test]
fn group_pause_stopping_the_childs_current_report_keeps_it_stopped_after_delivery() {
    stop_delivered_report(|_, child| json!({"op":"stop","thread":child,"turn":2}));
}

#[test]
fn group_pause_stopping_a_child_keeps_its_report_stopped_while_a_sibling_works() {
    let (mut plan, child) = unpaused_command();
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='collecting'"), 1);
    stop_running_report(&mut plan, &child, json!({"op":"stop","thread":child}));
    personal_turn_beside_late_report(&mut plan, &child, "collecting");
    assert_eq!(plan.row(1)["state"], "working");
    assert_eq!(plan.row(2)["state"], "starting");
}

#[test]
fn group_pause_stopping_a_child_keeps_its_report_stopped_and_the_result_ready() {
    let (mut plan, child) = after_assigned_command();
    change(&mut plan, "resume-group");
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='ready'"), 1);
    stop_running_report(&mut plan, &child, json!({"op":"stop","thread":child}));
    personal_turn_beside_late_report(&mut plan, &child, "ready");
    plan.end_parent(1);
    let (_, report) = plan.report(2);
    assert_eq!(report.len(), 1);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 1);
}

fn personal_turn_beside_report_helper() -> (Plan, String) {
    let (mut plan, child) = after_assigned_command();
    change(&mut plan, "resume-group");
    plan.end_parent(1);
    plan.report(2);
    start_report(&mut plan, &child, 1);
    plan.working.pair.harness.push_event(report_helper(&child, "working"));
    plan.wake();
    finish_report(&mut plan, &child, 2, "done");
    plan.working.follows_up(&child, 3);
    plan.working.pair.harness.take_calls();
    (plan, child)
}

#[test]
fn a_delegates_helper_cannot_schedule_during_the_persons_next_turn() {
    let (mut plan, child) = personal_turn_beside_report_helper();
    let work = &mut plan.working;
    work.turn_to(&child);
    work.pair.harness.register_subagent("report-helper", Some(&child));
    cannot_schedule(work, "report-helper");
    let time = json!({"on":"time","every_minutes":30,"note":"Check the chapter."});
    let reply = work.asks(&child, "set_wait", time).unwrap_err();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(work.pair.count("waits WHERE kind='time'"), 1);
}

#[test]
fn group_pause_stopping_a_previous_report_keeps_its_helpers_late_reply_stopped() {
    let (mut plan, child) = personal_turn_beside_report_helper();
    let stop = json!({"op":"stop","thread":child,"turn":2});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    assert!(plan.working.told_to_stop("report-helper"));
    assert!(!plan.working.told_to_stop(&child));
    plan.working.pair.harness.push_event(report_helper(&child, "stopped"));
    plan.rest();
    plan.working.pair.harness.take_calls();
    late_report(&mut plan, &child);
    assert!(plan.working.told_to_stop(&child));
    finish_report(&mut plan, &child, 4, "stopped");
    assert_eq!(plan.working.turn_state(&child, 3), "working");
    plan.working.finishes(&child, 3);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
}

#[test]
fn group_pause_stopping_a_personal_turn_preserves_a_previous_reports_helper() {
    let (mut plan, child) = personal_turn_beside_report_helper();
    let stop = json!({"op":"stop","thread":child,"turn":3});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    assert!(!plan.working.told_to_stop("report-helper"));
    plan.working.stops(&child, 3);
    plan.working.pair.harness.push_event(report_helper(&child, "done"));
    plan.rest();
    plan.working.follows_up(&child, 4);
    plan.working.pair.harness.take_calls();
    late_report(&mut plan, &child);
    assert!(!plan.working.told_to_stop(&child));
    finish_report(&mut plan, &child, 5, "done");
    plan.working.finishes(&child, 4);
    assert_eq!(plan.working.turn_state(&child, 4), "done");
}

#[test]
fn group_pause_stop_all_keeps_a_delivered_report_stopped() {
    stop_delivered_report(|_, _| json!({"op":"stop-all"}));
}

fn stop_delivered_report(stop: impl FnOnce(&str, &str) -> Value) {
    let (mut plan, child) = after_assigned_command();
    change(&mut plan, "resume-group");
    plan.end_parent(1);
    plan.report(2);
    plan.end_parent(2);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 1);
    let request = stop(&plan.working.parent, &child);
    stop_running_report(&mut plan, &child, request);
    personal_turn_beside_late_report(&mut plan, &child, "delivered");
}

fn stop_running_report(plan: &mut Plan, child: &str, request: Value) {
    start_report(plan, child, 1);
    plan.working.pair.harness.take_calls();
    assert_eq!(by_person(&mut plan.working.pair, &request)["reply"], "ok");
    assert_stopped_once(plan, child);
    finish_report(plan, child, 2, "stopped");
    assert_eq!(plan.row(0)["state"], "done");
}

fn assert_stopped_once(plan: &Plan, session: &str) {
    let calls = plan.working.pair.harness.calls();
    let cancelled = calls
        .iter()
        .filter(|call| matches!(call, RecordedCall::CancelSession { session_id } if session_id == session));
    assert_eq!(cancelled.count(), 1, "{session}");
}

fn personal_turn_beside_late_report(plan: &mut Plan, child: &str, delivery: &str) {
    plan.working.follows_up(child, 3);
    plan.working.pair.harness.take_calls();
    late_report(plan, child);
    assert!(plan.working.told_to_stop(child));
    finish_report(plan, child, 4, "stopped");
    assert_eq!(plan.working.turn_state(child, 3), "working");
    assert_eq!(
        plan.working
            .pair
            .count(&format!("task_groups WHERE delivery='{delivery}'")),
        1
    );
    work_after_report(plan, child, 3);
    plan.working.finishes(child, 3);
    assert_eq!(plan.working.turn_state(child, 3), "done");
}

fn late_report(plan: &mut Plan, child: &str) {
    plan.working.pair.harness.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: child.into(),
        message: String::new(),
        source: crowbar_lever::harness::OwnTurnSource::Report {
            turn: 1,
            reference: "late-report".into(),
        },
    });
    plan.rest();
}

#[test]
fn group_pause_parent_stop_still_catches_a_late_report_after_delivery() {
    stopped_after_delivery(false, false);
}

#[test]
fn group_pause_parent_stop_still_catches_a_delivered_tasks_report_after_restart() {
    let (mut plan, child) = after_assigned_command();
    change(&mut plan, "resume-group");
    plan.end_parent(1);
    plan.report(2);
    stop_report_with_helper(&mut plan, &child, 2, false);
    plan.end_parent(2);
    let mut plan = waiting::again(plan);
    plan.working.pair.harness.report_own_turns();
    let follow = json!({"op":"send","thread":child,"text":"Check the references."});
    assert_eq!(person(&mut plan.working.pair, &follow)["turn"], 3);
    plan.working.opens(&child, 3, MODEL);
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &child, 2);
    assert!(plan.working.told_to_stop(&child));
    finish_report(&mut plan, &child, 4, "stopped");
    assert_eq!(plan.working.turn_state(&child, 3), "working");
    work_after_report(&mut plan, &child, 3);
    plan.working.finishes(&child, 3);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
}

#[test]
fn group_pause_retries_a_parent_stop_after_the_delivered_tasks_report_ends() {
    for nested in [false, true] {
        stopped_after_delivery(true, nested);
    }
}

#[test]
fn group_pause_parent_stop_catches_a_report_after_a_nested_result_reached_both_parents() {
    stopped_after_delivery(false, true);
}

fn stopped_after_delivery(pending: bool, nested: bool) {
    let (mut plan, child) = if nested {
        let (mut plan, middle, child) = nested_group();
        pause_during_command(&mut plan, &child, 1);
        plan.working.finishes(&middle, 1);
        change(&mut plan, "resume-group");
        assert!(plan.working.prompt_in(&middle, 2).is_some());
        plan.working.finishes(&middle, 2);
        (plan, child)
    } else {
        let (mut plan, child) = after_assigned_command();
        change(&mut plan, "resume-group");
        (plan, child)
    };
    plan.end_parent(1);
    plan.report(2);
    let parent = plan.working.parent.clone();
    assert_eq!(
        plan.working.pair.count("task_groups WHERE delivery='delivered'"),
        if nested { 2 } else { 1 }
    );
    stop_report_with_helper(&mut plan, &child, 2, pending);
    plan.working.pair.harness.take_calls();
    late_report(&mut plan, &child);
    assert!(plan.working.told_to_stop(&child));
    let late = if pending { 4 } else { 3 };
    finish_report(&mut plan, &child, late, "stopped");
    assert_eq!(plan.working.turn_state(&parent, 2), "working");
    assert_eq!(
        plan.working.pair.count("task_groups WHERE delivery='delivered'"),
        if nested { 2 } else { 1 }
    );
    assert_eq!(plan.row(0)["state"], "done");
    if nested {
        plan.working.follows_up(&child, late + 1);
    } else {
        continue_in_new_group(&mut plan, &child, false);
        assert!(plan.working.prompt_in(&child, late + 1).is_some());
    }
    plan.working.pair.harness.take_calls();
    work_after_report(&mut plan, &child, late + 1);
    plan.working.finishes(&child, late + 1);
    assert_eq!(plan.working.turn_state(&child, late + 1), "done");
}

fn stop_report_with_helper(plan: &mut Plan, child: &str, report: u64, pending: bool) {
    start_report(plan, child, 1);
    assert_eq!(plan.working.turn_state(child, report), "working");
    plan.working.pair.harness.push_event(report_helper(child, "working"));
    plan.wake();
    if pending {
        plan.working
            .pair
            .db
            .execute_batch(
                "CREATE TRIGGER hold_stop BEFORE UPDATE OF stop_scope ON tasks
                 WHEN NEW.stop_scope IS NOT NULL BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
        plan.working.pair.harness.take_calls();
        let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
        let result = by_person(&mut plan.working.pair, &stop);
        assert_eq!(result["code"], "storage-error", "{result}");
    } else {
        stop_first_group(plan, false);
    }
    for session in [child, "report-helper"] {
        assert_stopped_once(plan, session);
    }
    plan.working.pair.harness.push_event(report_helper(child, "stopped"));
    finish_report(plan, child, report, "stopped");
    if pending {
        plan.working.pair.harness.take_calls();
        start_report(plan, child, report);
        assert!(plan.working.told_to_stop(child));
        finish_report(plan, child, report + 1, "stopped");
        plan.working.pair.db.execute_batch("DROP TRIGGER hold_stop").unwrap();
        plan.until("the assignment Stop is saved", |p| {
            p.working.pair.count("tasks WHERE stop_scope IS NOT NULL") == 1
        });
    }
}

#[test]
fn group_pause_refreshes_the_earlier_report_when_a_child_has_a_new_assignment() {
    let (mut plan, child) = unpaused_command();
    continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    change(&mut plan, "pause-group");
    plan.told.clear();
    start_report(&mut plan, &child, 1);
    assert_announced(&mut plan, "unsupported");
    plan.told.clear();
    plan.working.pair.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: child.clone(),
        outcome: TurnOutcome::Done,
    });
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 3), "done");
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert_announced(&mut plan, "paused");
}

#[test]
fn group_pause_announces_a_delayed_report_on_a_completed_assignment() {
    let (mut plan, child) = after_assigned_command();
    plan.told.clear();
    start_report(&mut plan, &child, 1);
    assert_announced(&mut plan, "unsupported");
    plan.told.clear();
    plan.told.extend(plan.working.finishes(&child, 2));
    plan.rest();
    assert_announced(&mut plan, "paused");
}

fn assert_announced(plan: &mut Plan, state: &str) {
    assert_eq!(plan.row(0)["pause"]["state"], state);
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == state),
        "missing {state} update"
    );
}

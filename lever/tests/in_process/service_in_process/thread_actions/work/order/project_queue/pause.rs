use super::*;

mod activity;
mod continuations;

fn control(plan: &mut Plan, op: &str) -> Value {
    let group = plan.row(0)["group"].clone();
    let frame = json!({"op":op,"thread":plan.working.parent,"group":group});
    by_person(&mut plan.working.pair, &frame)
}

fn change(plan: &mut Plan, op: &str) {
    let reply = control(plan, op);
    assert_eq!(reply["reply"], "ok", "{op} {reply}");
}

fn set_reminder(plan: &mut Plan, child: &str) {
    plan.working.wait_for_notification(child, "Check the chapter.", false);
}

fn set_personal_reminder(plan: &mut Plan, child: &str) {
    let reply = plan.working.calls_tool(
        child,
        "set_wait",
        json!({"on":"time","in_minutes":60,"note":"Check the chapter."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
}

fn queue(plan: &mut Plan, child: &str, message: &str) {
    plan.working.pair.harness.set_decline_steer(true);
    let follow = json!({"op":"send","thread":child,"text":message});
    let sent = person(&mut plan.working.pair, &follow);
    assert_eq!(sent["reply"], "queued", "{sent}");
}

fn continue_in_new_group(plan: &mut Plan, child: &str, remove_project: bool) -> String {
    let parent = plan.working.parent.clone();
    let pair = &mut plan.working.pair;
    if remove_project {
        pair.db
            .execute_batch(
                "UPDATE threads SET project_id=NULL,project_choices=NULL,project_state='matched';
                 DELETE FROM project_folders; DELETE FROM projects;",
            )
            .unwrap();
    }
    pair.harness.take_calls();
    refresh(pair, "fake");
    answer_models(pair, MODEL);
    let next = with("fake", &json!({"continue_child":child}));
    let accepted = receipt(&plan.working.passes_on(&parent, "again", &next));
    assert_eq!(accepted["tasks"][0]["child"], child);
    accepted["tasks"][0]["task"].as_str().unwrap().into()
}

fn interrupted_with_pending_input(mut plan: Plan, child: &str, outcome: &str, pending: &str) {
    plan.rest();
    assert_eq!(
        plan.working.pair.count("turns WHERE turn_number=2"),
        0,
        "{}",
        plan.row(0)
    );
    assert_eq!(plan.working.pair.count(pending), 1);
    assert_eq!(plan.row(0)["state"], "interrupted");
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    if outcome == "stop" {
        change(&mut plan, "stop-group");
        plan.rest();
        assert_eq!(plan.working.pair.count(pending), 0);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        assert_eq!(plan.row(0)["state"], "interrupted");
        return;
    }
    if outcome == "revoke" {
        continuations::clear_project(&plan);
    }
    change(&mut plan, "resume-group");
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, child);
    open_on(&mut plan.working, child, child, FULL, MODEL);
    assert_eq!(plan.working.prompt_in(child, 2).is_some(), outcome == "resume");
    plan.rest();
    assert_eq!(plan.working.pair.count(pending), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
    assert_eq!(plan.row(0)["state"], "interrupted");
}

#[test]
fn pause_preserves_order_and_leaves_the_project_place_for_a_sibling_group() {
    let assignments = [step("fake", "Index", &[]), step("fake", "Summary", &[])];
    let mut plan = limited(&assignments);
    let parent = plan.working.parent.clone();
    plan.open(0);
    let sibling = give_to(&mut plan.working, &parent, "other");
    let other = sibling["task"].as_str().unwrap();
    assert!(child_of(&plan.working, other).is_empty());
    change(&mut plan, "pause-group");
    change(&mut plan, "pause-group");
    assert_eq!(capacity(&mut plan.working, &parent)["project"]["queued"], 1);
    plan.ends(0, "Index ready.", TurnOutcome::Done);
    plan.until("the sibling gets the free place", |p| {
        !child_of(&p.working, other).is_empty()
    });
    let child = child_of(&plan.working, other);
    plan.working.opens(&child, 1, MODEL);
    plan.working.finishes(&child, 1);
    plan.waits(1);
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(
        plan.give(&request("group", &assignments))["tasks"][1]["task"],
        plan.ids[1]
    );
    change(&mut plan, "resume-group");
    change(&mut plan, "resume-group");
    assert_eq!(plan.row(1)["pause"], json!({"state":"released","revision":2}));
    let prompt = plan.open(1);
    assert!(prompt.contains("Summary now."), "{prompt}");
    let summary = plan.child(1).unwrap();
    plan.rest();
    let calls = plan.working.pair.harness.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &summary))
            .count(),
        1
    );
    assert_eq!(plan.working.pair.count("tasks"), 3);
}

#[test]
fn resume_checks_the_current_project_policy_before_releasing_a_queued_brief() {
    let mut plan = limited(&[assign("fake"), asks("codex", "parent")]);
    plan.open(0);
    change(&mut plan, "pause-group");
    let pair = &mut plan.working.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["fake"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    plan.ends(0, "Checked.", TurnOutcome::Done);
    plan.waits(1);
    change(&mut plan, "resume-group");
    let row = waiting::ends_from(&mut plan, 1, "failed");
    assert!(
        row["error"].as_str().unwrap().contains("does not allow delegation"),
        "{row}"
    );
    assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 1);
}

fn permission(child: &str, handle: u64) -> HarnessEvent {
    HarnessEvent::PermissionRequested {
        thread_id: child.into(),
        harness_subagent_id: None,
        subagent_title: None,
        handle,
        harness_call_id: format!("check-{handle}"),
        kind: Some("command".into()),
        title: "Check the index".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    }
}

fn ask(plan: &mut Plan, index: usize) -> Value {
    let child = plan.child(index).unwrap();
    plan.working
        .pair
        .harness
        .push_event(permission(&child, 77 + index as u64));
    plan.until("a request waits", |plan| plan.row(index)["waiting"] == true);
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", &child);
    json!({"op":"answer","thread":child,"request":request,"answer":"once"})
}

fn approvals(plan: &Plan) -> usize {
    plan.working
        .pair
        .harness
        .calls()
        .iter()
        .filter(|call| matches!(call, RecordedCall::AnswerPermission {answer:Some(answer),..} if answer=="once"))
        .count()
}

#[test]
fn a_pause_distinguishes_an_operation_a_request_and_a_queued_start() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":2}));
    let mut plan = Plan::on(working, "group", &three([&[], &[], &[]]));
    plan.open(0);
    plan.open(1);
    let answer = ask(&mut plan, 1);
    let running = plan.child(0).unwrap();
    plan.working.pair.harness.push_event(moved_command(&running, "working"));
    plan.until("the operation starts", |p| {
        p.working.pair.count("acts WHERE state='working'") == 1
    });
    change(&mut plan, "pause-group");
    for (index, state) in ["finishing", "waiting", "paused"].into_iter().enumerate() {
        let row = plan.row(index);
        assert_eq!(row["pause"], json!({"state":state,"revision":1}), "{row}");
    }
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    assert_eq!(approvals(&plan), 0);
    plan.told.clear();
    plan.working.pair.harness.push_event(moved_command(&running, "done"));
    plan.until("the parent sees that the harness continues its turn", |p| {
        p.told
            .iter()
            .any(|task| task["id"] == p.ids[0] && task["pause"]["state"] == "unsupported")
    });
    assert_eq!(plan.row(0)["pause"]["state"], "unsupported");
    plan.ends(0, "Checked the API.", TurnOutcome::Done);
    plan.waits(2);
    assert_eq!(plan.row(1)["waiting"], true);
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    plan.ends(1, "Tests ready.", TurnOutcome::Done);
    plan.finish(2, "All ready.");
    plan.end_parent(1);
    let (_, report) = plan.report(2);
    assert_eq!(report.len(), 3);
    plan.rest();
    assert_eq!(plan.parent_turns(), "2");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn a_late_answer_cannot_release_a_stopped_group_or_repeat_its_work_after_restart() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let answer = ask(&mut plan, 0);
    change(&mut plan, "pause-group");
    change(&mut plan, "stop-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "error");
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
    assert_eq!(approvals(&plan), 0);
    let mut plan = waiting::again(plan);
    plan.rest();
    for index in 0..2 {
        let row = plan.row(index);
        assert_eq!(row["group_stopped"], true, "{row}");
        assert_eq!(row["state"], "stopped", "{row}");
        assert_eq!(row["pause"]["state"], "released", "{row}");
    }
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "error");
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(plan.child(1), None);
    assert_eq!(plan.parent_turns(), "1");
}

#[test]
fn a_restart_keeps_the_pause_and_resume_never_repeats_an_uncertain_prompt() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let answer = ask(&mut plan, 0);
    change(&mut plan, "pause-group");
    let mut plan = waiting::again(plan);
    plan.waits(1);
    let row = plan.row(0);
    assert_eq!(row["state"], "interrupted", "{row}");
    assert_eq!(row["pause"]["state"], "paused", "{row}");
    assert_eq!(plan.row(1)["pause"]["state"], "paused");
    let stale = json!({"op":"recover-tasks","thread":plan.working.parent,"group":row["group"],
        "revision":row["recovery"]["revision"],"action":{"kind":"send-again","task":row["id"]}});
    assert_eq!(by_person(&mut plan.working.pair, &stale)["reply"], "error");
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "error");
    plan.waits(1);
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER skip_recovery BEFORE UPDATE OF recovery_version ON task_groups
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let reply = control(&mut plan, "resume-group");
    assert_eq!(reply["code"], "storage-error", "{reply}");
    assert_eq!(plan.row(0)["pause"], row["pause"]);
    plan.working
        .pair
        .db
        .execute_batch("DROP TRIGGER skip_recovery")
        .unwrap();
    change(&mut plan, "resume-group");
    assert_eq!(by_person(&mut plan.working.pair, &stale)["reply"], "error");
    plan.open(1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    assert_eq!(plan.parent_turns(), "1");
    assert_eq!(approvals(&plan), 0);
    assert!(
        !plan
            .working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| { matches!(c, RecordedCall::SendPrompt {thread_id,..} if thread_id==&child) })
    );
}

#[test]
fn a_dependency_that_passes_while_paused_starts_once_after_a_new_folder_check() {
    let mut plan = Plan::new(
        FULL,
        "each",
        &[step("opencode", "API", &[]), step("claude", "Summary", &[1])],
    );
    plan.open(0);
    plan.working.pair.harness.set_session_mode("main", "ask-first");
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    plan.waits(1);
    waiting::until_checked(&mut plan);
    change(&mut plan, "pause-group");
    plan.waits(1);
    assert_eq!(plan.row(1)["pause"]["state"], "paused");
    change(&mut plan, "resume-group");
    let prompt = plan.open(1);
    assert!(prompt.contains("Twelve calls."), "{prompt}");
    assert_eq!(plan.working.pair.count("tasks"), 2);
}

#[test]
fn only_the_person_in_the_owning_parent_controls_a_group() {
    let mut plan = limited(&[assign("fake")]);
    let group = plan.row(0)["group"].clone();
    let parent = plan.working.parent.clone();
    for op in ["pause-group", "resume-group"] {
        let other = json!({"op":op,"thread":plan.working.pair.target,"group":group});
        assert_eq!(by_person(&mut plan.working.pair, &other)["code"], "refused");
        let frame = json!({"op":op,"thread":parent,"group":group});
        let pair = &mut plan.working.pair;
        let from_thread = pair
            .service
            .handle_thread_request(PERSON, true, &parent, &frame, &mut pair.log);
        assert_eq!(from_thread.reply.unwrap()["code"], "refused");
        assert_eq!(person(pair, &frame)["reply"], "ok");
    }
}

#[test]
fn a_live_request_keeps_the_whole_group_paused_when_its_access_was_revoked() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let answer = ask(&mut plan, 0);
    change(&mut plan, "pause-group");
    let pair = &mut plan.working.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["codex"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    let reply = control(&mut plan, "resume-group");
    assert_eq!(reply["code"], "refused", "{reply}");
    assert!(
        reply["message"].as_str().unwrap().contains("does not allow delegation"),
        "{reply}"
    );
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    plan.waits(1);
    let restore = json!({"op":"set-project-delegation","expected":rules["projects"],"projects":[]});
    assert_eq!(by_person(&mut plan.working.pair, &restore)["reply"], "ok");
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn a_new_pause_or_stop_beats_a_late_resume_check() {
    for op in ["pause-group", "stop-group"] {
        let mut plan = limited(&[assign("fake")]);
        plan.open(0);
        let answer = ask(&mut plan, 0);
        change(&mut plan, "pause-group");
        let frame = json!({"op":"resume-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
        let pair = &mut plan.working.pair;
        let pending = pair.service.handle_request(123, true, false, &frame, &mut pair.log);
        assert!(pending.reply.is_none(), "{:?}", pending.reply);
        change(&mut plan, op);
        let pair = &mut plan.working.pair;
        let late = project_reply(&mut pair.service, &mut pair.log, 123);
        assert_eq!(late["code"], "refused", "{late}");
        assert_eq!(person(pair, &answer)["reply"], "error");
        assert_eq!(approvals(&plan), 0);
        if op == "pause-group" {
            assert_eq!(plan.row(0)["pause"]["state"], "waiting");
        } else {
            assert_eq!(plan.row(0)["group_stopped"], true);
        }
    }
}

#[test]
fn an_extra_request_in_the_same_turn_invalidates_an_earlier_resume() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let first = ask(&mut plan, 0);
    change(&mut plan, "pause-group");
    let frame = json!({"op":"resume-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    let pending = pair.service.handle_request(123, true, false, &frame, &mut pair.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    pair.harness.push_event(permission(&child, 99));
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(pair.count("requests WHERE state='waiting'"), 2);
    let late = project_reply(&mut pair.service, &mut pair.log, 123);
    assert_eq!(late["code"], "refused", "{late}");
    assert_eq!(person(pair, &first)["code"], "refused");
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &first)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn a_finished_answer_waits_for_resume_and_reaches_the_parent_once() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    change(&mut plan, "pause-group");
    plan.end_parent(1);
    plan.ends(0, "A saved answer.", TurnOutcome::Done);
    plan.rest();
    assert_eq!(plan.parent_turns(), "1");
    assert_eq!(plan.row(0)["state"], "done");
    change(&mut plan, "resume-group");
    let (text, report) = plan.report(2);
    assert_eq!(report.len(), 1);
    assert!(text.contains("A saved answer."), "{text}");
    plan.end_parent(2);
    plan.rest();
    assert_eq!(plan.parent_turns(), "2");
}

fn nested_after_crash() -> (Plan, String, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.open(1);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    plan.working.breaks_off(&middle, 1);
    let follow = json!({"op":"send","thread":middle,"text":"Check the next chapter."});
    assert_eq!(person(&mut plan.working.pair, &follow)["reply"], "sent");
    plan.working.opens(&middle, 2, MODEL);
    (plan, middle, child)
}

fn nested_group() -> (Plan, String, String) {
    nested_group_on(HarnessKind::OpenCode)
}

fn nested_group_on(kind: HarnessKind) -> (Plan, String, String) {
    let mut plan = Plan::on(parent_on(kind, FULL), "group", &[assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    (plan, middle, child)
}

#[test]
fn an_inherited_pause_follows_only_attached_work_and_ends_at_promotion() {
    let (mut plan, middle, child) = nested_group();
    change(&mut plan, "pause-group");
    let nested = plan.working.row_of(&middle, &child);
    assert_eq!(
        nested["pause"],
        json!({"revision":1,"state":"unsupported","inherited":true}),
        "{nested}"
    );
    let wrong = json!({"op":"resume-group","thread":middle,"group":nested["group"]});
    assert_eq!(person(&mut plan.working.pair, &wrong)["code"], "refused");
    let extra = json!({"op":"delegate","thread":middle,"turn":1,"key":"other","assignments":[assign("fake")]});
    assert_eq!(by_person(&mut plan.working.pair, &extra)["code"], "refused");
    assert_eq!(plan.working.promote()["reply"], "ok");
    let released = plan.working.row_of(&middle, &child);
    assert_eq!(
        released["pause"],
        json!({"revision":2,"state":"released"}),
        "{released}"
    );
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.turn_state(&child, 1), "working");
    plan.working.finishes(&child, 1);
    assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
}

#[test]
fn a_paused_assignment_checks_policy_before_its_first_prompt() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    change(&mut plan, "pause-group");
    let mode = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
    open_on(&mut plan.working, &child, "first", &mode, MODEL);
    plan.rest();
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    let pair = &mut plan.working.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["codex"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    change(&mut plan, "resume-group");
    plan.until("the revoked start fails", |p| p.row(0)["state"] == "failed");
    let row = plan.row(0);
    assert_eq!(
        row["error"], "Delegation is disabled for this task. Check the project and instance in Lever Settings.",
        "{row}"
    );
    assert!(
        !plan
            .working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c,RecordedCall::SendPrompt{thread_id,..} if thread_id==&child))
    );
}

#[test]
fn pause_and_release_are_atomic_even_if_the_revision_cannot_be_saved() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    for (op, was_paused) in [("pause-group", false), ("resume-group", true)] {
        for failure in ["IGNORE", "ABORT, 'full'"] {
            plan.working
                .pair
                .db
                .execute_batch(&format!(
                    "CREATE TRIGGER reject_revision BEFORE INSERT ON meta WHEN NEW.key GLOB 'pause_revision:*'
                 BEGIN SELECT RAISE({failure}); END;"
                ))
                .unwrap();
            let reply = control(&mut plan, op);
            assert_eq!(reply["code"], "storage-error", "{reply}");
            for index in 0..2 {
                let row = plan.row(index);
                assert_eq!(row.get("pause").is_some(), was_paused, "{row}");
                if was_paused {
                    assert_eq!(row["pause"]["revision"], 1, "{row}");
                }
            }
            plan.working
                .pair
                .db
                .execute_batch("DROP TRIGGER reject_revision")
                .unwrap();
        }
        change(&mut plan, op);
    }
    assert_eq!(plan.row(1)["pause"], json!({"state":"released","revision":2}));
}

#[test]
fn a_notice_waits_for_resume_and_reaches_a_live_parent_once() {
    let mut plan = Plan::new(FULL, "each", &[assign("fake")]);
    plan.open(0);
    change(&mut plan, "pause-group");
    plan.ends(0, "A saved answer.", TurnOutcome::Done);
    let notices = |plan: &Plan| {
        plan.working
            .pair
            .harness
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::Steer{thread_id,..} if thread_id==&plan.working.parent))
            .count()
    };
    plan.rest();
    assert_eq!(notices(&plan), 0);
    change(&mut plan, "resume-group");
    let notice = plan.takes_notice();
    assert!(notice.contains("\"outcome\":\"finished\""), "{notice}");
    plan.rest();
    assert_eq!(notices(&plan), 1);
}

#[test]
fn a_subgroup_that_was_already_paused_stays_paused_when_its_parent_resumes() {
    let (mut plan, middle, child) = nested_group();
    let nested = plan.working.row_of(&middle, &child);
    let request = |op: &str| json!({"op":op,"thread":middle,"group":nested["group"]});
    let pause = request("pause-group");
    let resume = request("resume-group");
    assert_eq!(person(&mut plan.working.pair, &pause)["reply"], "ok");
    change(&mut plan, "pause-group");
    assert_eq!(plan.working.row_of(&middle, &child)["pause"]["inherited"], true);
    assert_eq!(person(&mut plan.working.pair, &resume)["code"], "refused");
    change(&mut plan, "resume-group");
    assert_eq!(
        plan.working.row_of(&middle, &child)["pause"],
        json!({"state":"unsupported","revision":3})
    );
    assert_eq!(person(&mut plan.working.pair, &resume)["reply"], "ok");
    assert_eq!(plan.working.row_of(&middle, &child)["pause"]["state"], "released");
}

#[test]
fn a_live_request_cannot_resume_under_a_different_project_or_a_replaced_folder() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let answer = ask(&mut plan, 0);
    change(&mut plan, "pause-group");
    let parent = plan.working.parent.clone();
    let project = plan.working.text("SELECT project_id FROM threads WHERE id=?1", &parent);
    plan.working
        .pair
        .db
        .execute(
            "UPDATE threads SET project_id=NULL,project_choices=NULL,project_state='matched' WHERE id=?1",
            [&parent],
        )
        .unwrap();
    let denied = control(&mut plan, "resume-group");
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    assert_eq!(approvals(&plan), 0);
    plan.working
        .pair
        .db
        .execute("UPDATE threads SET project_id=?2 WHERE id=?1", [&parent, &project])
        .unwrap();
    let folder = plan.working.pair.project.clone();
    let saved = folder.with_extension("original");
    std::fs::rename(&folder, &saved).unwrap();
    std::fs::create_dir(&folder).unwrap();
    let denied = control(&mut plan, "resume-group");
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    assert_eq!(approvals(&plan), 0);
    std::fs::remove_dir(&folder).unwrap();
    std::fs::rename(&saved, &folder).unwrap();
    change(&mut plan, "resume-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn a_request_that_outlasts_its_prompt_can_be_answered_only_after_resume() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let answer = ask(&mut plan, 0);
    let child = plan.child(0).unwrap();
    plan.working.pair.harness.set_decline_steer(true);
    let follow_up = json!({"op":"send","thread":child,"text":"Check the summary."});
    let queued = person(&mut plan.working.pair, &follow_up);
    assert_eq!(queued["reply"], "queued", "{queued}");
    change(&mut plan, "pause-group");
    plan.working.finishes(&child, 1);
    plan.until("the paused queue can sleep", |p| {
        p.working.pair.service.poll_timeout_ms() != 0
    });
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(person(&mut plan.working.pair, &follow_up)["code"], "refused");
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    change(&mut plan, "resume-group");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn resume_checks_every_waiting_session_before_releasing_any_request() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    plan.open(0);
    plan.open(1);
    let answers = [ask(&mut plan, 0), ask(&mut plan, 1)];
    change(&mut plan, "pause-group");
    let mode = plan.row(1)["mode"].as_str().unwrap().to_owned();
    plan.working.pair.harness.set_session_mode(SESSIONS[1], "plan");
    plan.wake();
    let denied = control(&mut plan, "resume-group");
    assert_eq!(denied["code"], "refused", "{denied}");
    for answer in &answers {
        assert_eq!(person(&mut plan.working.pair, answer)["code"], "refused");
    }
    assert_eq!(approvals(&plan), 0);
    plan.working.pair.harness.set_session_mode(SESSIONS[1], &mode);
    plan.wake();
    change(&mut plan, "resume-group");
    for answer in &answers {
        assert_eq!(person(&mut plan.working.pair, answer)["reply"], "ok");
    }
    assert_eq!(approvals(&plan), 2);
}

#[test]
fn group_pause_shows_the_work_below_a_child_that_finished_its_turn() {
    use crowbar_protocol::lever::TaskSummary;

    let (mut plan, middle, child) = nested_group();
    plan.working.finishes(&middle, 1);
    change(&mut plan, "pause-group");
    assert_eq!(plan.working.turn_state(&child, 1), "working");
    let row: TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    assert_eq!(row.delegates_status().as_deref(), Some("Waiting for 1 delegate"));
    assert_eq!(TaskSummary::group_status(&[row]), Some("New starts paused"));
}

#[test]
fn group_pause_rechecks_the_first_folder_if_it_changes_while_the_second_is_pending() {
    use super::super::super::copies::{copying, repository};
    let working = parent_on(HarnessKind::OpenCode, FULL);
    std::fs::write(working.pair.project.join("text"), "Original.").unwrap();
    repository(&working.pair.project);
    let mut plan = Plan::on(working, "group", &[copying(&json!({})), copying(&json!({}))]);
    plan.open(0);
    plan.open(1);
    let answers = [ask(&mut plan, 0), ask(&mut plan, 1)];
    let (_, path) = plan.working.copy_of(&plan.child(0).unwrap());
    change(&mut plan, "pause-group");
    let frame = json!({"op":"resume-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let pair = &mut plan.working.pair;
    let pending = pair.service.handle_request(123, true, false, &frame, &mut pair.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    crate::service_in_process::copies::wait_for_copy_step(&pair.service);
    let checked = pair.service.on_wake(&mut pair.log);
    assert!(checked.replies.iter().all(|r| r.peer_id != 123));
    let saved = PathBuf::from(&path).with_extension("saved");
    std::fs::rename(&path, &saved).unwrap();
    std::fs::create_dir(&path).unwrap();
    let denied = project_reply(&mut pair.service, &mut pair.log, 123);
    assert_eq!(denied["code"], "refused", "{denied}");
    for answer in &answers {
        assert_eq!(person(pair, answer)["code"], "refused");
    }
    assert_eq!(approvals(&plan), 0);
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&saved, &path).unwrap();
    change(&mut plan, "resume-group");
    for answer in &answers {
        assert_eq!(person(&mut plan.working.pair, answer)["reply"], "ok");
    }
    assert_eq!(approvals(&plan), 2);
}

fn direct_turn_between_reports() -> (Plan, String, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.open(1);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    assert_eq!(plan.row(0)["state"], "working");
    assert_eq!(plan.row(0)["child"]["turn"], 1);
    (plan, middle, child)
}

fn carry_report(plan: &mut Plan, middle: &str, child: &str) {
    plan.working.finishes(middle, 2);
    plan.working.finishes(child, 1);
    assert!(plan.working.prompt_in(middle, 3).is_some());
    assert_eq!(plan.row(0)["child"]["turn"], 3);
}

fn interrupt_report(plan: &mut Plan, middle: &str) {
    plan.working.pair.harness.mark_exited(middle);
    plan.until("the nested report was interrupted", |p| {
        p.row(0)["state"] == "interrupted"
    });
}

fn resume_personal_turn(plan: &mut Plan, middle: &str, wake: bool) {
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=4"), 0);
    continuations::clear_project(plan);
    change(plan, "resume-group");
    if wake {
        activity::wake_reply_queue(plan, middle);
    }
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, middle);
    open_on(&mut plan.working, middle, middle, FULL, MODEL);
    assert!(
        plan.working.prompt_in(middle, 4).is_some(),
        "{}",
        plan.working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=4", middle)
    );
}

fn resume_saved_input(mut plan: Plan, child: &str, pending: &str, revoke: bool) -> Plan {
    for _ in 0..2 {
        plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.row(0)["pause"]["state"], "paused");
        assert_eq!(plan.working.pair.count(pending), 1);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    }
    if revoke {
        continuations::clear_project(&plan);
    }
    change(&mut plan, "resume-group");
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, child);
    open_on(&mut plan.working, child, child, FULL, MODEL);
    assert_eq!(plan.working.prompt_in(child, 2).is_some(), !revoke);
    plan.rest();
    assert_eq!(plan.working.pair.count(pending), 0);
    assert_eq!(continuations::follow_up_prompts(&plan, child), usize::from(!revoke));
    plan
}

fn saved_input_after_restart(plan: Plan, child: &str, pending: &str, revoke: bool) {
    let task = plan.ids[0].clone();
    let mut plan = resume_saved_input(plan, child, pending, revoke);
    assert_eq!(plan.working.text(
        "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number=2",
        child,
    ), task);
    for _ in 0..2 {
        plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.working.pair.count(pending), 0);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number>=2"), 1);
        assert_eq!(continuations::follow_up_prompts(&plan, child), 0);
        assert_eq!(
            plan.working.turn_state(child, 2),
            if revoke { "failed" } else { "interrupted" }
        );
    }
}

fn failed_group_queue_drop(plan: &mut Plan, child: &str, expected: &[&str]) {
    let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    failed_queue_drop(plan, child, expected, &stop, &[]);
}

fn refuse_queue_drop(plan: &mut Plan) {
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_drop BEFORE UPDATE OF state ON queued WHEN NEW.state='dropped'
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
}

fn failed_queue_drop(plan: &mut Plan, child: &str, expected: &[&str], stop: &Value, repeated: &[&Value]) {
    let group = match stop["group"].as_str() {
        Some(group) => group.to_owned(),
        None => {
            let parent = stop["thread"].as_str().unwrap();
            plan.working.row_of(parent, child)["group"].as_str().unwrap().to_owned()
        }
    };
    let group_stop = stop["op"] == "stop-group";
    refuse_queue_drop(plan);
    let pair = &mut plan.working.pair;
    let failed = pair.service.handle_request(PERSON, true, false, stop, &mut pair.log);
    assert_eq!(failed.reply.unwrap()["code"], "storage-error");
    let dropped = |event: &crowbar_lever::service::Broadcast| {
        event.thread_id == child && event.message["event"] == "queued" && event.message["state"] == "dropped"
    };
    assert!(!failed.broadcasts.iter().any(dropped));
    assert_eq!(pair.count("queued WHERE state='queued'"), expected.len() as i64);
    let send = json!({"op":"send","thread":child,"text":"A new question."});
    assert_eq!(by_person(pair, &send)["code"], "storage-error");
    for &request in repeated {
        let reply = by_person(pair, request);
        assert_eq!(reply["code"], "storage-error", "{request} {reply}");
        assert_eq!(pair.count("queued WHERE state='queued'"), expected.len() as i64);
    }
    pair.db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
    let path = pair._dir.0.join("restart.sqlite");
    pair.db.execute("VACUUM INTO ?1", [path.to_str().unwrap()]).unwrap();
    let check = |db: &rusqlite::Connection| {
        let stopped = db
            .query_row(
                "SELECT stopped=?2 AND delivery='suppressed' FROM task_groups WHERE id=?1",
                rusqlite::params![group, group_stop],
                |row| row.get::<_, bool>(0),
            )
            .unwrap();
        assert!(stopped);
        let states = db
            .prepare("SELECT state FROM queued WHERE thread_id=?1 ORDER BY seq")
            .unwrap()
            .query_map([child], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(states, expected);
    };
    let restarted = Store::open(&path, unix_now()).unwrap();
    check(&rusqlite::Connection::open(&path).unwrap());
    restarted.close().unwrap();
    let wake = pair.service.on_wake(&mut pair.log);
    assert_eq!(
        wake.broadcasts.iter().filter(|event| dropped(event)).count(),
        expected.iter().filter(|state| **state == "dropped").count()
    );
    check(&pair.db);
    assert!(!pair.service.on_wake(&mut pair.log).broadcasts.iter().any(dropped));
}

fn refuse_message_until_inputs_release(plan: &mut Plan, child: &str, key: &str) {
    let pair = &mut plan.working.pair;
    let follow = json!({"op":"send","thread":child,"text":"Check the next chapter."});
    for failure in ["ABORT,'full'", "IGNORE"] {
        pair.db
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_release BEFORE DELETE ON meta WHEN OLD.key GLOB '{key}:*'
                 BEGIN SELECT RAISE({failure}); END;"
            ))
            .unwrap();
        let failed = person(pair, &follow);
        assert_eq!(failed["code"], "storage-error", "{failed}");
        assert_eq!(pair.count("turns WHERE turn_number=2"), 0);
        assert_eq!(pair.count("queued WHERE from_person"), 0);
        assert_eq!(pair.count(&format!("meta WHERE key GLOB '{key}:*'")), 1);
        pair.db.execute_batch("DROP TRIGGER refuse_release").unwrap();
    }
}

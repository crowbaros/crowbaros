use super::*;

mod reminder;

#[test]
fn recovery_a_reopened_unpaused_question_checks_access_at_submission_and_at_delivery() {
    for revoke in ["before", "during", "never"] {
        let (plan, child, _original) = outstanding_desktop_ask(false);
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        let (finish, pending) = std::sync::mpsc::channel();
        let mut pending = Some(pending);
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("restored.sock"), move |_| {
            Answer::Hold(pending.take().unwrap())
        });
        pair.service.set_root_helper_socket(helper.path.clone());
        let revoke_access = |plan: &mut Plan| {
            let pair = &mut plan.working.pair;
            let rules = json!({"op":"set-project-delegation","expected":[],
                "projects":[{"folder":pair.project,"allowed":["codex"]}]});
            assert_eq!(by_person(pair, &rules)["reply"], "ok");
        };
        if revoke == "before" {
            revoke_access(&mut plan);
            plan.until("the question is withdrawn", |p| p.working.pair.count("root_asks") == 0);
            assert!(helper.requests().is_empty());
        } else {
            plan.until("the question reaches the helper", |_| !helper.requests().is_empty());
            plan.working.pair.service.retry_parked_questions_for_test();
            plan.rest();
            if revoke == "during" {
                revoke_access(&mut plan);
            }
            finish.send(Answer::No).unwrap();
            plan.until("the helper answers", |p| p.working.pair.count("root_asks") == 0);
            open_on(&mut plan.working, &child, &child, FULL, MODEL);
            assert_eq!(
                plan.working.prompt_in(&child, 2).is_some(),
                revoke == "never",
                "{revoke}"
            );
            assert_eq!(helper.requests().len(), 1);
            assert_eq!(
                plan.working.turn_state(&child, 2),
                if revoke == "during" { "failed" } else { "working" }
            );
            assert_eq!(plan.working.text(
                "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number=2",
                &child,
            ), plan.ids[0]);
        }
        let mut plan = waiting::again(plan);
        plan.working.pair.service.set_root_helper_socket(helper.path.clone());
        plan.rest();
        assert_eq!(helper.requests().len(), usize::from(revoke != "before"));
        assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    }
}

fn after_nested_report<T>(prepare: impl FnOnce(&mut Plan, &str) -> T) -> (Plan, String, T) {
    let mut plan = Plan::new(FULL, "group", &[assign("opencode")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    let input = prepare(&mut plan, &child);
    plan.working.finishes(&child, 1);
    plan.working.finishes(&middle, 1);
    plan.until("the middle assignment receives its report", |p| {
        p.working.pair.count("task_groups WHERE delivery='delivered'") == 1
    });
    (waiting::again(plan), child, input)
}

fn revoke_middle(plan: &mut Plan) {
    let pair = &mut plan.working.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["fake"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
}

fn check_nested_delivery(mut plan: Plan, child: &str, revoke: bool) {
    open_on(&mut plan.working, child, child, FULL, MODEL);
    assert_eq!(plan.working.prompt_in(child, 2).is_some(), !revoke, "revoke={revoke}");
    assert_eq!(continuations::follow_up_prompts(&plan, child), usize::from(!revoke));
    assert_eq!(
        plan.working.turn_state(child, 2),
        if revoke { "failed" } else { "working" }
    );
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(continuations::follow_up_prompts(&plan, child), 0);
}

#[test]
fn recovery_a_nested_answer_checks_the_middle_assignment_after_its_report() {
    for revoke in [false, true] {
        let (mut plan, child, _original) = after_nested_report(park_desktop_ask);
        let pair = &mut plan.working.pair;
        let (finish, pending) = std::sync::mpsc::channel();
        let mut pending = Some(pending);
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("nested.sock"), move |_| {
            Answer::Hold(pending.take().unwrap())
        });
        pair.service.set_root_helper_socket(helper.path.clone());
        pair.service.retry_parked_questions_for_test();
        plan.until("the helper receives the question", |_| !helper.requests().is_empty());
        if revoke {
            revoke_middle(&mut plan);
        }
        finish.send(Answer::No).unwrap();
        plan.until("the helper answers", |p| p.working.pair.count("root_asks") == 0);
        check_nested_delivery(plan, &child, revoke);
        assert_eq!(helper.requests().len(), 1);
    }
}

#[test]
fn recovery_a_nested_reminder_checks_the_middle_assignment_after_its_report() {
    for revoke in [false, true] {
        let (mut plan, child, ()) = after_nested_report(set_reminder);
        if revoke {
            revoke_middle(&mut plan);
        }
        make_due(&plan, &child);
        check_nested_delivery(plan, &child, revoke);
    }
}

fn make_due(plan: &Plan, child: &str) {
    assert_eq!(
        plan.working
            .pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [child])
            .unwrap(),
        1
    );
}

fn hold_nested_reminder(plan: &mut Plan, child: &str) -> impl FnOnce(&mut Service) + use<> {
    set_reminder(plan, child);
    plan.working.finishes(child, 1);
    make_due(plan, child);
    let mut check = None;
    plan.until("the reminder reaches its folder check", |p| {
        check = p.working.pair.service.hold_prompt_folder_for_test(child);
        check.is_some()
    });
    check.unwrap()
}

#[test]
fn a_nested_reminder_rechecks_its_parents_after_promotion_during_the_folder_check() {
    for (promote, allowed) in [
        (true, None),
        (true, Some("codex")),
        (false, Some("fake")),
        (false, Some("codex")),
    ] {
        let (mut plan, middle, child) = nested_group();
        let release = hold_nested_reminder(&mut plan, &child);
        let pair = &mut plan.working.pair;
        if promote {
            let promote = json!({"op":"promote","thread":middle,"task":plan.ids[0]});
            let reply = by_person(pair, &promote);
            assert_eq!(reply["reply"], "ok", "{reply}");
        }
        if let Some(instance) = allowed {
            let rules = json!({"op":"set-project-delegation","expected":[],
                "projects":[{"folder":pair.project,"allowed":[instance]}]});
            assert_eq!(by_person(pair, &rules)["reply"], "ok");
        }
        release(&mut pair.service);
        let permitted = allowed != Some("codex");
        assert_eq!(
            plan.working.prompt_in(&child, 2).is_some(),
            permitted,
            "{promote} {allowed:?}"
        );
        assert_eq!(continuations::follow_up_prompts(&plan, &child), usize::from(permitted));
    }
}

#[test]
fn a_nested_reminder_keeps_the_folder_timeout_reason() {
    let (mut plan, _, child) = nested_group();
    let release = hold_nested_reminder(&mut plan, &child);
    let pair = &mut plan.working.pair;
    release(&mut pair.service);
    pair.service.expire_project_checks_for_test();
    assert!(plan.working.prompt_in(&child, 2).is_none());
    let error = plan
        .working
        .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child);
    assert!(error.contains("in time"), "{error}");
}

fn check_top_start(mut plan: Plan, child: &str) {
    let parent = plan.working.parent.clone();
    open_on(&mut plan.working, child, child, FULL, MODEL);
    plan.rest();
    assert_eq!(plan.working.turn_state(child, 2), "working");
    assert_eq!(continuations::follow_up_prompts(&plan, child), 0);
    open_on(&mut plan.working, &parent, "main", FULL, MODEL);
    assert!(plan.working.prompt_in(child, 2).is_some());
    assert_eq!(continuations::follow_up_prompts(&plan, child), 1);
}

#[test]
fn a_nested_reminder_waits_for_the_top_session_to_open() {
    let (mut plan, child, ()) = after_nested_report(set_reminder);
    let parent = plan.working.parent.clone();
    let sent = json!({"op":"send","thread":parent,"text":"Where were we?"});
    assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
    make_due(&plan, &child);
    plan.until("the reminder starts", |p| {
        p.working.pair.count("turns WHERE turn_number=2 AND origin='wait'") == 1
    });
    check_top_start(plan, &child);
}

#[test]
fn a_nested_answer_waits_for_the_top_session_to_open() {
    let (mut plan, child, _original) = after_nested_report(park_desktop_ask);
    let parent = plan.working.parent.clone();
    let pair = &mut plan.working.pair;
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("nested.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    pair.service.retry_parked_questions_for_test();
    plan.until("the helper answers", |p| p.working.pair.count("root_asks") == 0);
    let sent = json!({"op":"send","thread":parent,"text":"Where were we?"});
    assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
    check_top_start(plan, &child);
    assert_eq!(helper.requests().len(), 1);
}

#[test]
fn a_report_back_to_a_nested_reminder_checks_the_outer_assignment() {
    for revoke in [false, true] {
        let mut plan = Plan::new(FULL, "group", &[assign("opencode")]);
        let outer = plan.child(0).unwrap();
        plan.working.opens(&outer, 1, MODEL);
        let assignments = [
            step("fake", "Check the index", &[]),
            step("fake", "Check the notes", &[]),
        ];
        let reply = plan
            .working
            .calls_tool(&outer, "delegate", request("group", &assignments));
        let group = receipt(&reply);
        let middle = group["tasks"][0]["child"].as_str().unwrap();
        plan.working.opens(middle, 1, MODEL);
        set_reminder(&mut plan, middle);
        plan.working.finishes(middle, 1);
        make_due(&plan, middle);
        assert!(plan.working.prompt_in(middle, 2).is_some());
        let (leaf, _) = plan.working.child_of(middle, "check", &assign("fake"));
        plan.working.finishes(&leaf, 1);
        if revoke {
            revoke_middle(&mut plan);
        }
        plan.working.finishes(middle, 2);
        let delivered = plan.working.prompt_in(middle, 3).is_some();
        assert_eq!(
            plan.working.pair.count(
                "task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.turn_number=3 AND t.origin='task-result'"
            ),
            1
        );
        assert_eq!(delivered, !revoke, "{revoke}");
    }
}

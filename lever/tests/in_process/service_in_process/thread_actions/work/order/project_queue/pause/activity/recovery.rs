use super::*;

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
        assert_eq!(
            plan.working
                .pair
                .db
                .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&child])
                .unwrap(),
            1
        );
        check_nested_delivery(plan, &child, revoke);
    }
}

use super::*;

#[test]
fn rechecks_a_readers_reminder_before_sending() {
    reader_input(false, false);
}

#[test]
fn rechecks_a_readers_reminder_when_the_harness_returns() {
    reader_input(false, true);
}

#[test]
fn rechecks_a_readers_nested_report_before_sending() {
    reader_input(true, false);
}

fn reader_input(report: bool, offline: bool) {
    for revoke in [true, false] {
        let mut plan = Plan::new(FULL, "group", &[asks("opencode", "files-only")]);
        let child = plan.child(0).unwrap();
        let model = plan.row(0)["model"].as_str().unwrap().to_owned();
        let mode = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
        plan.working.opens(&child, 1, &model);
        let below = if report {
            Some(plan.working.child_of(&child, "files", &assign("opencode")).0)
        } else {
            set_reminder(&mut plan, &child);
            plan.working.notify_wait(&child);
            None
        };
        finish_before_wake(&mut plan, &child, 1);
        if let Some(below) = below {
            finish_before_wake(&mut plan, &below, 1);
        }
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        if offline {
            plan = without_harness(plan);
            plan.rest();
            assert_eq!(plan.row(0)["state"], "done");
        }
        if revoke {
            clear_project(&plan);
        }
        if offline {
            plan = waiting::again(plan);
        }
        plan.until("the reader begins its next turn", |p| {
            p.working.pair.count("turns WHERE turn_number=2") == 1
        });
        assert_eq!(plan.row(0)["child"]["turn"], if report { 2 } else { 1 });
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        open_on(&mut plan.working, &child, &child, &mode, &model);
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
        if revoke {
            let error = plan
                .working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child);
            assert!(error.contains("project changed"), "{error}");
        }
    }
}

#[test]
fn rechecks_the_middle_reader_before_delivering_a_reminder() {
    for revoke in [false, true] {
        let mut plan = Plan::new(FULL, "group", &[asks("codex", "commands")]);
        let middle = plan.child(0).unwrap();
        plan.working.opens(&middle, 1, "gpt");
        let choice = asks("opencode", "files-only");
        let (child, _) = plan.working.child_of(&middle, "files", &choice);
        let model = choice["model"].as_str().unwrap();
        let mode = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
        set_reminder(&mut plan, &child);
        plan.working.notify_wait(&child);
        finish_before_wake(&mut plan, &middle, 1);
        finish_before_wake(&mut plan, &child, 1);
        plan = without_harness(plan);
        plan.rest();
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 1);
        assert_eq!(plan.working.pair.count("waits WHERE pending IS NOT NULL"), 1);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        plan = waiting::again(plan);
        if revoke {
            let pair = &mut plan.working.pair;
            let rules = json!({"op":"set-project-delegation","expected":[],
                "projects":[{"folder":pair.project,"allowed":["fake","opencode"]}]});
            assert_eq!(by_person(pair, &rules)["reply"], "ok");
        }
        plan.until("the reader begins its next turn", |p| {
            p.working.pair.count("task_input_turns") == 1
        });
        open_on(&mut plan.working, &child, &child, &mode, model);
        assert_eq!(plan.working.text(
            "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number=2",
            &child,
        ), plan.working.task_id(&child));
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke, "revoke={revoke}");
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
        assert_eq!(
            plan.working.turn_state(&child, 2),
            if revoke { "failed" } else { "working" }
        );
    }
}

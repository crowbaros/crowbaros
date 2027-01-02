use super::*;

#[test]
fn a_reader_sends_the_persons_queued_message_once_after_the_assignment() {
    for offline in [false, true] {
        let mut plan = Plan::new(FULL, "group", &[asks("opencode", "files-only")]);
        let child = plan.child(0).unwrap();
        let model = plan.row(0)["model"].as_str().unwrap().to_owned();
        let mode = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
        plan.working.opens(&child, 1, &model);
        queue(&mut plan, &child, "Read chapter two.");
        finish_before_wake(&mut plan, &child, 1);
        if offline {
            plan = without_harness(plan);
            plan.rest();
            assert_eq!(plan.row(0)["state"], "done");
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
            plan = waiting::again(plan);
            plan.rest();
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
            activity::wake_reply_queue(&mut plan, &child);
        }
        plan.until("the reader begins its next turn", |p| {
            p.working.pair.count("turns WHERE turn_number=2") == 1
        });
        assert_eq!(plan.row(0)["child"]["turn"], 1);
        open_on(&mut plan.working, &child, &child, &mode, &model);
        let prompt = plan.working.prompt_in(&child, 2).unwrap();
        assert!(prompt.contains("Read chapter two."));
        assert_eq!(
            plan.working
                .pair
                .count("queued WHERE state='queued' AND text='Check the references.'"),
            i64::from(offline)
        );
        assert_eq!(follow_up_prompts(&plan, &child), 1);
        assert_eq!(plan.working.pair.count("task_input_turns"), 0);
    }
}

#[test]
fn a_readers_nested_report_checks_its_project_before_sending() {
    reader_report(false);
}

#[test]
fn a_readers_nested_report_checks_its_parents_permission_before_sending() {
    reader_report(true);
}

fn reader_report(nested: bool) {
    for revoke in [true, false] {
        let reader = asks("opencode", "files-only");
        let first = if nested {
            asks("codex", "commands")
        } else {
            reader.clone()
        };
        let mut plan = Plan::new(FULL, "group", &[first]);
        let first = plan.child(0).unwrap();
        let model = reader["model"].as_str().unwrap();
        let child = if nested {
            plan.working.opens(&first, 1, "gpt");
            plan.working.child_of(&first, "files", &reader).0
        } else {
            plan.working.opens(&first, 1, model);
            first
        };
        let mode = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
        let below = plan.working.child_of(&child, "index", &assign("opencode")).0;
        finish_before_wake(&mut plan, &child, 1);
        finish_before_wake(&mut plan, &below, 1);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        if revoke {
            if nested {
                let pair = &mut plan.working.pair;
                let rules = json!({"op":"set-project-delegation","expected":[],
                    "projects":[{"folder":pair.project,"allowed":["fake","opencode"]}]});
                assert_eq!(by_person(pair, &rules)["reply"], "ok");
            } else {
                clear_project(&plan);
            }
        }
        plan.until("the reader begins its next turn", |p| {
            p.working.pair.count("turns WHERE turn_number=2") == 1
        });
        open_on(&mut plan.working, &child, &child, &mode, model);
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
        if revoke {
            let error = plan
                .working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child);
            assert!(
                if nested {
                    error.contains("delegation") || error.contains("assignment")
                } else {
                    error.contains("project changed")
                },
                "{error}"
            );
        }
    }
}

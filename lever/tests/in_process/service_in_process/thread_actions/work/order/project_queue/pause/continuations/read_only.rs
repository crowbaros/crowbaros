use super::*;

#[test]
fn group_pause_rechecks_a_readers_queued_message_before_sending() {
    reader_input(false, false);
}

#[test]
fn group_pause_rechecks_a_readers_queued_message_when_the_harness_returns() {
    reader_input(false, true);
}

#[test]
fn group_pause_rechecks_a_readers_nested_report_before_sending() {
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
            queue(&mut plan, &child, "Read chapter two.");
            None
        };
        change(&mut plan, "pause-group");
        plan.working.finishes(&child, 1);
        if let Some(below) = below {
            plan.working.finishes(&below, 1);
        }
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        if offline {
            plan = without_harness(plan);
            plan.rest();
            change(&mut plan, "resume-group");
            plan.rest();
            assert_eq!(plan.row(0)["state"], "done");
        }
        if revoke {
            clear_project(&plan);
        }
        if offline {
            plan = waiting::again(plan);
        } else {
            change(&mut plan, "resume-group");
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

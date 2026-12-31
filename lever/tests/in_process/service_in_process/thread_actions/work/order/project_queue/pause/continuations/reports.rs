use super::*;

#[test]
fn group_pause_releases_a_nested_report_after_resuming() {
    nested_report(false, Recipient::Attached);
}

#[test]
fn group_pause_checks_the_assignment_before_a_nested_report() {
    nested_report(false, Recipient::Revoked);
}

#[test]
fn group_pause_releases_a_nested_report_that_has_already_claimed_its_turn() {
    nested_report(true, Recipient::Attached);
}

#[test]
fn group_pause_checks_the_assignment_for_an_already_claimed_nested_report() {
    nested_report(true, Recipient::Revoked);
}

#[test]
fn group_pause_promoting_a_nested_report_supersedes_the_assignment_check() {
    nested_report(true, Recipient::Promoted);
}

enum Recipient {
    Attached,
    Revoked,
    Promoted,
}

fn nested_report(claimed: bool, recipient: Recipient) {
    let (plan, middle, child) = nested_group();
    resume_nested_report(plan, middle, child, claimed, recipient);
}

#[test]
fn group_pause_rechecks_the_assignment_for_a_nested_report_in_a_copy() {
    for recipient in [Recipient::Revoked, Recipient::Attached] {
        let (mut plan, middle) = copies::running_copy();
        let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
        resume_nested_report(plan, middle, child, false, recipient);
    }
}

fn resume_nested_report(mut plan: Plan, middle: String, child: String, claimed: bool, recipient: Recipient) {
    let revoke = matches!(recipient, Recipient::Revoked);
    plan.working.finishes(&middle, 1);
    if claimed {
        let pair = &mut plan.working.pair;
        pair.service
            .advance_quiet_for_test(&middle, Duration::from_secs(600))
            .unwrap();
        pair.service.on_wake(&mut pair.log);
        assert!(pair.service.advance_quiet_for_test(&middle, Duration::ZERO).is_none());
        plan.working.finishes(&child, 1);
        plan.until("the nested report claims its turn", |p| {
            p.working.state(&middle) == "working"
        });
        assert_eq!(plan.working.turn_state(&middle, 2), "working");
    }
    change(&mut plan, "pause-group");
    if revoke {
        clear_project(&plan);
    }
    if claimed {
        open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
    } else {
        plan.working.finishes(&child, 1);
    }
    plan.rest();
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    change(&mut plan, "resume-group");
    if matches!(recipient, Recipient::Promoted) {
        promote_during_folder_check(&mut plan);
    }
    let sent = plan.working.prompt_in(&middle, 2).is_some();
    assert_eq!(
        sent,
        !revoke,
        "{}",
        plan.working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &middle)
    );
    assert_eq!(follow_up_prompts(&plan, &middle), usize::from(!revoke));
}

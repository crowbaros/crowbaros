use super::*;

#[test]
fn resuming_a_moved_retry_keeps_its_grant_and_allows_unrelated_work() {
    for has_role in [true, false] {
        for after_reports in [false, true] {
            let mut work = different_limits(has_role);
            refuse_reader(&mut work, has_role, Some(1), false);
            let retry = replacing(&work, 0, 1, as_reviewer(asking::assign("opencode"), has_role));
            let given = asking::receipt(&asking::reply(
                &mut work.pair,
                asking::request("retry", std::slice::from_ref(&retry)),
            ));
            let task = &given["tasks"][0];
            assert_eq!(task["access"], "files-only", "{given}");
            let child = task["child"].as_str().unwrap();
            let model = retry["model"].as_str().unwrap();
            work.opens(child, 1, model);
            work.pair.harness.mark_exited(child);
            work.rows_until(|work| work.task_of(child) == "interrupted");
            let mut other = named(asking::asks("opencode", "files-only"), "researcher");
            other["replaces_task"] = task["task"].clone();
            approve_choices(&mut work, "move", &[other], None);

            let parent = work.parent.clone();
            work.sends_again(&parent, child);
            work.opens(child, 2, model);
            assert_eq!(work.task_of(child), "working");
            assert_eq!(work.text("SELECT mode FROM threads WHERE id=?1", child), task["mode"]);
            if after_reports {
                work.finishes(child, 2);
                assert_eq!(work.task_of(child), "done");
                finish_report(&mut work, 2);
                finish_report(&mut work, 3);
            }
            let unrelated = named(asking::assign("fake"), "implementer");
            approve_choices(&mut work, "unrelated", &[unrelated], None);
        }
    }
}

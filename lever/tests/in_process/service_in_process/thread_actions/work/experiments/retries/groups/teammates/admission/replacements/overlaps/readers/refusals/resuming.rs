use super::*;

#[test]
fn resuming_a_moved_retry_keeps_its_grant_and_allows_unrelated_work() {
    for has_role in [true, false] {
        for after_reports in [false, true] {
            let mut work = different_limits(has_role);
            refuse_reader(&mut work, has_role, Some(1), false);
            let retry = replacing(&work, 0, 1, as_reviewer(asking::assign("opencode"), has_role));
            let child = resume_moved_retry(&mut work, &retry);
            if after_reports {
                work.finishes(&child, 2);
                assert_eq!(work.task_of(&child), "done");
                finish_report(&mut work, 2);
                finish_report(&mut work, 3);
            }
            let unrelated = named(asking::assign("fake"), "implementer");
            approve_choices(&mut work, "unrelated", &[unrelated], None);
        }
    }
}

fn resume_moved_retry(work: &mut Working, retry: &Value) -> String {
    let given = asking::receipt(&asking::reply(
        &mut work.pair,
        asking::request("retry", std::slice::from_ref(retry)),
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
    approve_choices(work, "move", &[other], None);

    let parent = work.parent.clone();
    work.sends_again(&parent, child);
    work.opens(child, 2, model);
    assert_eq!(work.task_of(child), "working");
    assert_eq!(work.text("SELECT mode FROM threads WHERE id=?1", child), task["mode"]);
    child.to_owned()
}

#[test]
fn a_resumed_retry_cannot_restore_a_transferred_limit_when_the_last_reader_is_replaced() {
    for has_role in [true, false] {
        for finish_first in [false, true] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group_in(&[reader.clone(), reader.clone()], true);
            std::fs::write(work.pair.project.join("text"), "original").unwrap();
            copies::repository(&work.pair.project);
            let held = refuse_reader(&mut work, has_role, Some(0), false);
            let retry = replacing(&work, 0, 0, reader.clone());
            let child = resume_moved_retry(&mut work, &retry);
            let twin = replacing(&work, 0, 1, reader);
            check_reader_limit(&work, &held, twin["replaces_task"].as_str().unwrap());
            if finish_first {
                work.finishes(&child, 2);
                finish_report(&mut work, 2);
                finish_report(&mut work, 3);
            }
            replace_with_writer(&mut work, has_role, 0, 1);
            let turn = if finish_first { 4 } else { 2 };
            assert_eq!(
                work.text(
                    "SELECT CAST(coalesce(replaced_turn,0) AS TEXT) FROM tasks WHERE id=?1",
                    &held
                ),
                turn.to_string()
            );
            if !finish_first {
                work.finishes(&child, 2);
            }
            for report in turn..=4 {
                finish_report(&mut work, report);
            }
            check_default(&mut work, has_role, "parent");
        }
    }
}

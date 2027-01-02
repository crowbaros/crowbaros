use super::*;

mod admission;

fn failed_reader_with_refused_experiment() -> Working {
    let mut work = second_look("parent");
    let reader = asking::asks("opencode", "files-only");
    let card = group_card(&mut work, "partial", &[reader.clone(), experiment()]);
    assert!(card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
    let parent = work.parent.clone();
    work.finishes(&parent, 2);
    work.prompt_in(&parent, 3).unwrap();
    work
}

#[test]
fn a_failed_reader_cannot_change_a_refused_teammates_access() {
    confirm_change(failed_reader_with_refused_experiment(), 2);
}

fn confirm_change(mut work: Working, expected: i64) {
    let changed = with("opencode", &json!({"role":"reviewer","access":"files-only"}));
    let changed = replacing(&work, 0, 1, changed);
    let card = replacement(&mut work, changed);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("Requested:") && detail.contains("reviewer · Full access"),
        "{card}"
    );
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    ask_for_more(&mut work);
    assert_eq!(asking::tasks(&work.pair), expected);
}

#[test]
fn a_failed_reader_leaves_the_refused_teammates_original_retry_available() {
    for retry_reader in [false, true] {
        let mut work = failed_reader_with_refused_experiment();
        if retry_reader {
            let reader = replacing(&work, 0, 0, asking::asks("opencode", "files-only"));
            let mut request = asking::request("read", std::slice::from_ref(&reader));
            request["report"] = json!("group");
            let given = asking::receipt(&asking::reply(&mut work.pair, request));
            assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
            fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
            let parent = work.parent.clone();
            work.finishes(&parent, 3);
            work.prompt_in(&parent, 4).unwrap();
        }
        retry_reviewer(work, if retry_reader { 4 } else { 3 });
    }
}

fn retry_reviewer(mut work: Working, expected: i64) {
    let reviewer = with("opencode", &json!({"role":"reviewer","access":"parent"}));
    let source = replacing(&work, 0, 1, reviewer.clone());
    let retry = asking::request("same", std::slice::from_ref(&source));
    let call = tool(&work.pair, "main", "delegate", retry);
    let given = asking::receipt(&work.pair.response(&call));
    assert_eq!(
        work.text(
            "SELECT value FROM meta WHERE key='task_retry:'||?1",
            source["replaces_task"].as_str().unwrap()
        ),
        given["tasks"][0]["task"]
    );
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    assert_eq!(given["tasks"][0]["mode"], FULL, "{given}");
    let card = replacement(&mut work, reviewer);
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(asking::tasks(&work.pair), expected);
}

fn second_look(access: &str) -> Working {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    send_team(&mut work, access);
    refresh_parent(&mut work.pair);
    work
}

fn named(mut assignment: Value, role: &str) -> Value {
    assignment["role"] = json!(role);
    assignment
}

fn ask_for_more(work: &mut Working) {
    let before = asking::tasks(&work.pair);
    let write = asking::asks("opencode", "parent");
    let card = asking::card(&mut work.pair, asking::request("write", &[write]));
    assert!(
        card["detail"]
            .as_str()
            .unwrap()
            .contains("more than you chose for it: Files only"),
        "{card}"
    );
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), before);
}

fn read_independently(work: &mut Working) {
    let read = named(asking::asks("opencode", "files-only"), "reviewer");
    let call = tool(&work.pair, "main", "delegate", asking::request("separate", &[read]));
    let given = asking::receipt(&work.pair.response(&call));
    let task = &given["tasks"][0];
    assert_eq!(task["access"], "files-only", "{given}");
    let recorded = work.text(
        "SELECT person_chose||':'||EXISTS(SELECT 1 FROM meta WHERE key GLOB 'task_retry:*' AND value=?1)
         FROM tasks WHERE id=?1",
        task["task"].as_str().unwrap(),
    );
    assert_eq!(recorded, "0:0", "{given}");
}

#[test]
fn an_additional_reader_keeps_the_refused_reviewers_limit_without_an_extra_retry() {
    let read = asking::asks("opencode", "files-only");
    let researcher = named(read.clone(), "researcher");
    let trial = named(experiment(), "reviewer");
    let other = asking::assign("fake");
    let together = vec![(vec![researcher.clone(), read.clone(), trial.clone()], Some(2))];
    let unnamed = vec![(vec![read.clone(), read.clone(), trial.clone()], Some(2))];
    let split = vec![
        (vec![researcher.clone()], None),
        (vec![read.clone(), trial.clone()], Some(1)),
    ];
    let refused_first = vec![
        (vec![trial, other], Some(0)),
        (vec![researcher], None),
        (vec![read], None),
    ];
    for groups in [together, unnamed, split, refused_first] {
        let mut work = second_look("files-only");
        for (index, (assignments, refused)) in groups.iter().enumerate() {
            if index != 0 {
                refresh_parent(&mut work.pair);
            }
            approve_choices(&mut work, &format!("group-{index}"), assignments, *refused);
        }
        let parent = work.parent.clone();
        work.finishes(&parent, 2);
        work.prompt_in(&parent, 3).unwrap();
        ask_for_more(&mut work);
        read_independently(&mut work);
    }
}

#[test]
fn a_repeated_researcher_cannot_authorize_an_extra_reviewer() {
    for access in ["parent", "files-only"] {
        let mut work = second_look(access);
        let reader = named(asking::asks("opencode", "files-only"), "researcher");
        let trial = if access == "parent" {
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}}))
        } else {
            experiment()
        };
        let assignments = [reader.clone(), reader.clone(), named(trial, "reviewer")];
        let card = group_card(&mut work, "partial", &assignments);
        assert!(card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
        let given = allow_group(&mut work, &card);
        let tasks = &given["tasks"];
        assert!(tasks[2]["refusal"].is_string(), "{given}");
        let model = reader["model"].as_str().unwrap();
        fail(&mut work, &tasks[0], model);
        let child = tasks[1]["child"].as_str().unwrap();
        open_on(&mut work, child, "second", tasks[1]["mode"].as_str().unwrap(), model);
        work.finishes(child, 1);
        let parent = work.parent.clone();
        work.finishes(&parent, 2);
        work.prompt_in(&parent, 3).unwrap();
        let reviewer = named(asking::asks("opencode", access), "reviewer");
        let card = replacement(&mut work, reviewer);
        assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
        assert_eq!(asking::tasks(&work.pair), 3);
    }
}

fn unnamed_then_researcher(failed: bool) -> Working {
    let mut work = second_look("files-only");
    let reader = asking::asks("opencode", "files-only");
    let card = group_card(&mut work, "first", std::slice::from_ref(&reader));
    let given = allow_group(&mut work, &card);
    let task = &given["tasks"][0];
    let model = reader["model"].as_str().unwrap();
    if failed {
        fail(&mut work, task, model);
    } else {
        let child = task["child"].as_str().unwrap();
        work.opens(child, 1, model);
        work.finishes(child, 1);
    }
    refresh_parent(&mut work.pair);
    let assignments = [named(reader, "researcher"), named(experiment(), "reviewer")];
    approve_choices(&mut work, "second", &assignments, Some(1));
    let parent = work.parent.clone();
    work.finishes(&parent, 2);
    work.prompt_in(&parent, 3).unwrap();
    work
}

#[test]
fn a_failed_unnamed_reader_cannot_leave_a_reviewer_retry_after_a_second_start() {
    let mut work = unnamed_then_researcher(true);
    let reviewer = named(asking::asks("opencode", "files-only"), "reviewer");
    let card = replacement(&mut work, reviewer);
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(asking::tasks(&work.pair), 3);
}

#[test]
fn work_after_both_readers_finished_is_not_a_retry() {
    let mut work = unnamed_then_researcher(false);
    read_independently(&mut work);
    ask_for_more(&mut work);
}

fn another_role_on_the_same_target(refuse_other: bool) {
    for reverse in [false, true] {
        let mut work = second_look("files-only");
        let (start, trial, held) = if refuse_other {
            (
                named(asking::asks("opencode", "files-only"), "researcher"),
                named(experiment(), "implementer"),
                "reviewer",
            )
        } else {
            (
                named(asking::asks("opencode", "parent"), "implementer"),
                named(experiment(), "researcher"),
                "researcher",
            )
        };
        let mut groups = [(vec![start], None), (vec![trial, asking::assign("fake")], Some(0))];
        if reverse {
            groups.reverse();
        }
        approve_choices(&mut work, "first", &groups[0].0, groups[0].1);
        refresh_parent(&mut work.pair);
        approve_choices(&mut work, "second", &groups[1].0, groups[1].1);
        let parent = work.parent.clone();
        work.finishes(&parent, 2);
        work.prompt_in(&parent, 3).unwrap();
        check_remaining_member(
            &mut work,
            "Team second-look ·",
            held,
            "files-only",
            (usize::from(!reverse), 0),
        );
    }
}

#[test]
fn starting_a_different_role_keeps_the_refused_researchers_choice() {
    another_role_on_the_same_target(false);
}

#[test]
fn refusing_a_different_role_keeps_the_unused_reviewers_choice() {
    another_role_on_the_same_target(true);
}

fn failed_extra_reader() -> Working {
    let mut work = second_look("parent");
    let read = asking::asks("opencode", "files-only");
    let first = [
        named(read.clone(), "researcher"),
        named(asking::asks("opencode", "parent"), "reviewer"),
    ];
    let card = group_card(&mut work, "first", &first);
    let given = allow_group(&mut work, &card);
    let child = given["tasks"][0]["child"].as_str().unwrap();
    let model = read["model"].as_str().unwrap();
    work.opens(child, 1, model);
    work.finishes(child, 1);
    fail(&mut work, &given["tasks"][1], model);
    refresh_parent(&mut work.pair);
    let card = group_card(&mut work, "extra", std::slice::from_ref(&read));
    assert!(
        card["detail"].as_str().unwrap().contains("additional assignment"),
        "{card}"
    );
    let given = allow_group(&mut work, &card);
    fail(&mut work, &given["tasks"][0], model);
    finish_report(&mut work, 2);
    work
}

fn refused_trials() -> [Value; 2] {
    let reviewer = with(
        "opencode",
        &json!({"role":"reviewer","access":"parent","workspace":{"type":"copy"}}),
    );
    [experiment(), reviewer]
}

fn another_failed_reader_on_the_report(trial: Value) -> Working {
    let mut work = second_look("parent");
    let reader = asking::asks("opencode", "files-only");
    let mut assignments = [reader, trial];
    for turn in [2, 3] {
        if turn == 3 {
            assignments[1] = replacing(&work, 0, 1, assignments[1].clone());
        }
        let card = group_card(&mut work, &format!("try-{turn}"), &assignments);
        assert!(card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
        fail(&mut work, &given["tasks"][0], assignments[0]["model"].as_str().unwrap());
        finish_report(&mut work, turn);
    }
    work
}

fn finish_report(work: &mut Working, turn: u64) {
    let parent = work.parent.clone();
    work.finishes(&parent, turn);
    work.prompt_in(&parent, turn + 1).unwrap();
    refresh_parent(&mut work.pair);
}

#[test]
fn an_extra_failed_reader_does_not_change_the_reviewers_access() {
    confirm_change(failed_extra_reader(), 3);
}

#[test]
fn an_extra_failed_reader_leaves_the_reviewers_original_retry_available() {
    retry_reviewer(failed_extra_reader(), 4);
}

#[test]
fn a_failed_reader_on_the_report_does_not_change_the_reviewers_access() {
    for trial in refused_trials() {
        confirm_change(another_failed_reader_on_the_report(trial), 4);
    }
}

#[test]
fn a_failed_reader_on_the_report_leaves_the_reviewers_original_retry_available() {
    for trial in refused_trials() {
        retry_reviewer(another_failed_reader_on_the_report(trial), 5);
    }
}

fn another_refusal_on_the_report(sibling: Value) {
    let mut work = second_look("files-only");
    let researcher = named(asking::asks("opencode", "files-only"), "researcher");
    let trial = named(experiment(), "reviewer");
    approve_choices(&mut work, "first", &[researcher, trial.clone()], Some(1));
    finish_report(&mut work, 2);
    let sibling = replacing(&work, 0, 1, sibling);
    approve_choices(&mut work, "second", &[sibling, trial], Some(1));
    finish_report(&mut work, 3);
    ask_for_more(&mut work);
    read_independently(&mut work);
}

#[test]
fn an_unnamed_reader_on_the_report_keeps_the_refused_reviewers_limit() {
    another_refusal_on_the_report(asking::asks("opencode", "files-only"));
}

#[test]
fn a_researcher_on_the_report_keeps_the_refused_reviewers_limit() {
    another_refusal_on_the_report(named(asking::asks("opencode", "files-only"), "researcher"));
}

fn a_reviewer_and_reader_chosen_directly() -> Working {
    let reader = asking::asks("opencode", "files-only");
    let reviewer = named(asking::asks("opencode", "parent"), "reviewer");
    failed_group(&[reader, reviewer])
}

#[test]
fn a_directly_assigned_reader_cannot_change_the_reviewers_access() {
    confirm_change(a_reviewer_and_reader_chosen_directly(), 2);
}

#[test]
fn a_directly_assigned_reader_leaves_the_reviewers_original_retry_available() {
    retry_reviewer(a_reviewer_and_reader_chosen_directly(), 3);
}

fn failed_reviewers(experiment_first: bool) -> Working {
    let mut choices = [
        named(asking::asks("opencode", "files-only"), "reviewer"),
        named(experiment(), "reviewer"),
    ];
    if experiment_first {
        choices.reverse();
    }
    failed_group(&choices)
}

fn check_reviewer_limit(work: &mut Working) {
    let before = asking::tasks(&work.pair);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let card = replacement(work, writer);
    assert!(
        card["detail"]
            .as_str()
            .unwrap()
            .contains("more than you chose for it: Files only"),
        "{card}"
    );
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), before);
}

#[test]
fn a_refused_reviewer_keeps_the_limit_with_either_order_of_the_two_placements() {
    for experiment_first in [false, true] {
        for sibling in [asking::asks("opencode", "files-only"), asking::assign("fake")] {
            let mut work = failed_reviewers(experiment_first);
            let reader = usize::from(experiment_first);
            let assignments = [
                replacing(&work, 0, 1 - reader, sibling),
                replacing(&work, 0, reader, refused_trials()[1].clone()),
            ];
            let card = group_card(&mut work, "partial", &assignments);
            let given = allow_group(&mut work, &card);
            assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
            fail(&mut work, &given["tasks"][0], assignments[0]["model"].as_str().unwrap());
            finish_report(&mut work, 2);
            check_reviewer_limit(&mut work);
        }
    }
}

#[test]
fn approving_another_target_does_not_clear_a_refused_reviewers_files_only_limit() {
    for experiment_first in [false, true] {
        let mut work = failed_reviewers(experiment_first);
        let reader = asking::asks("opencode", "files-only");
        let refused = replacing(&work, 0, usize::from(experiment_first), refused_trials()[1].clone());
        approve_choices(&mut work, "partial", &[reader, refused], Some(1));
        finish_report(&mut work, 2);
        let other = replacing(&work, 0, usize::from(!experiment_first), asking::assign("fake"));
        approve_choices(&mut work, "other", &[other], None);
        finish_report(&mut work, 3);
        check_reviewer_limit(&mut work);
    }
}

#[test]
fn an_unreadable_reviewers_choice_cannot_be_treated_as_no_access_limit() {
    for (path, value) in [
        ("$.choice", json!({})),
        ("$.choice.members", json!([])),
        ("$.choice.members[0].role", json!("")),
        ("$.choice.members[0].target.model", json!("other")),
    ] {
        let mut work = failed_reviewers(false);
        let changed = work
            .pair
            .db
            .execute(
                "UPDATE meta SET value=json_set(value,?1,json(?2))
             WHERE key IN (SELECT 'task_role:'||id FROM tasks WHERE limited_to='files-only' AND system_copy IS NULL)",
                [path, &value.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let writer = asking::asks("opencode", "parent");
        let reply = asking::reply(&mut work.pair, asking::request("write", &[writer]));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(
            reply["text"],
            "Lever could not read or save this request. Try again later."
        );
        assert_eq!(asking::tasks(&work.pair), 2);
    }
}

#[test]
fn retries_record_the_original_reviewers_task_for_each_placement() {
    for experiment_first in [false, true] {
        for retry_experiment_first in [false, true] {
            let mut work = failed_reviewers(experiment_first);
            for copy in [retry_experiment_first, !retry_experiment_first] {
                let choice = if copy {
                    experiment()
                } else {
                    asking::asks("opencode", "files-only")
                };
                let key = if copy { "experiment" } else { "reader" };
                let original = usize::from(copy != experiment_first);
                let retry = asking::request(key, &[replacing(&work, 0, original, named(choice, "reviewer"))]);
                let given = asking::receipt(&asking::reply(&mut work.pair, retry));
                let task = &given["tasks"][0];
                assert_eq!(task.get("system_copy").is_some(), copy, "{given}");
                let original = work.text(
                    "SELECT CAST(t.system_copy IS NOT NULL AS TEXT) FROM tasks t
                     JOIN meta m ON m.key='task_retry:'||t.id
                     WHERE m.value=?1",
                    task["task"].as_str().unwrap(),
                );
                assert_eq!(original, if copy { "1" } else { "0" });
            }
            assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
            check_reviewer_limit(&mut work);
        }
    }
}

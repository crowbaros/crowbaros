use super::*;

fn new_copy() -> Value {
    with("codex", &json!({"access":"parent","workspace":{"type":"system_copy"}}))
}

fn standing_limits(work: &Working) -> i64 {
    work.pair.count(
        "tasks WHERE limited_to='files-only' AND system_copy IS NULL AND state='failed' AND replaced_turn IS NULL",
    )
}

fn replacement_for_failed_retry(repeat_copy: bool) {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let copy = if repeat_copy {
        named(experiment(), "reviewer")
    } else {
        new_copy()
    };
    let mut initial = vec![reader.clone()];
    if repeat_copy {
        initial.push(copy.clone());
    }
    let mut work = failed_group(&initial);
    let mut request = asking::request("retry", std::slice::from_ref(&reader));
    request["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, request));
    fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 2);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let card = group_card(&mut work, "again", &[writer, copy]);
    let given = allow_group(&mut work, &card);
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    assert!(given["tasks"][1]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 0);
}

#[test]
fn a_new_copy_beside_an_approved_replacement_releases_the_choice_and_its_failed_retry() {
    replacement_for_failed_retry(false);
}

#[test]
fn a_copy_retry_beside_an_approved_replacement_releases_the_choice_and_its_failed_retry() {
    replacement_for_failed_retry(true);
}

#[test]
fn an_approved_system_copy_can_replace_the_only_failed_reader() {
    let mut work = failed_group(&[asking::asks("opencode", "files-only")]);
    let card = group_card(&mut work, "instead", &[new_copy()]);
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 0);
}

#[test]
fn a_reviewer_moving_to_another_harness_beside_a_new_copy_replaces_the_named_choice() {
    let mut work = failed_group(&[named(asking::asks("opencode", "files-only"), "reviewer")]);
    let moved = named(asking::assign("fake"), "reviewer");
    let card = group_card(&mut work, "instead", &[moved, new_copy()]);
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["child"].is_string(), "{given}");
    assert!(given["tasks"][1]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 0);
}

fn twin_retry_group(other: &str, finish_one: bool) -> Working {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let sibling = named(asking::asks("opencode", other), "reviewer");
    let system = named(experiment(), "reviewer");
    let mut work = failed_group(&[reader.clone(), sibling, system]);
    let mut request = asking::request("retry", &[reader.clone(), reader.clone()]);
    request["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, request));
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
    for (i, task) in given["tasks"].as_array().unwrap().iter().enumerate() {
        assert_eq!(task["access"], "files-only", "{given}");
        let model = reader["model"].as_str().unwrap();
        if finish_one && i == 1 {
            let child = task["child"].as_str().unwrap();
            work.opens(child, 1, model);
            work.finishes(child, 1);
        } else {
            fail(&mut work, task, model);
        }
    }
    finish_report(&mut work, 2);
    work
}

fn check_replaced_pair(work: &mut Working, refuse: bool) {
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let mut assignments = vec![writer, named(experiment(), "reviewer")];
    if refuse {
        assignments.push(refused_trials()[1].clone());
    }
    let card = group_card(work, "replace", &assignments);
    let given = allow_group(work, &card);
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    assert!(given["tasks"][1]["system_copy"].is_object(), "{given}");
    if refuse {
        assert!(given["tasks"][2]["refusal"].is_string(), "{given}");
    }
    let chains =
        "tasks original JOIN meta link ON link.key='task_retry:'||original.id JOIN tasks retry ON retry.id=link.value";
    let equal = work
        .pair
        .count(&format!("{chains} WHERE original.replaced_turn IS retry.replaced_turn"));
    let retired = work.pair.count(&format!(
        "{chains} WHERE original.replaced_turn=3 AND retry.replaced_turn=3"
    ));
    let kept = work.pair.count(&format!(
        "{chains} WHERE original.replaced_turn IS NULL AND retry.replaced_turn IS NULL"
    ));
    assert_eq!((equal, retired, kept), (2, 1, 1), "{}", card["detail"]);
}

#[test]
fn an_approved_replacement_ends_only_one_of_two_identical_reviewers_and_its_retry() {
    for (access, finished, refused) in [
        ("files-only", false, false),
        ("files-only", false, true),
        ("parent", false, true),
        ("files-only", true, false),
    ] {
        let mut work = twin_retry_group(access, finished);
        check_replaced_pair(&mut work, refused);
    }
}

#[test]
fn a_second_identical_reader_still_limits_the_next_turn_after_its_sibling_is_replaced() {
    let mut work = twin_retry_group("files-only", true);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let system = named(experiment(), "reviewer");
    let card = group_card(&mut work, "replace", &[writer.clone(), system.clone()]);
    let given = allow_group(&mut work, &card);
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, writer["model"].as_str().unwrap());
    work.finishes(child, 1);
    finish_experiment(&mut work, &given["tasks"][1], &system);
    finish_report(&mut work, 3);
    asking::ask_before(&mut work.pair);
    check_reviewer_limit(&mut work);
}

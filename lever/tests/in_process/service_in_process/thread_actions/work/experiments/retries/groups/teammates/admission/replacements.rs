use super::*;

mod grants;
mod identity;
mod overlaps;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    Idle,
    BusyBeforeApproval,
    BusyDuringChecks,
}

fn message_child(work: &mut Working, child: &str) {
    let sent = by_person(
        &mut work.pair,
        &json!({"op":"send","thread":child,"text":"One more question."}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
}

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
    let mut request = asking::request("retry", &[replacing(&work, 0, 0, reader.clone())]);
    request["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, request));
    fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 2);
    let writer = replacing(&work, 1, 0, named(asking::asks("opencode", "parent"), "reviewer"));
    let copy = if repeat_copy {
        replacing(&work, 0, 1, copy)
    } else {
        copy
    };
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
    let copy = replacing(&work, 0, 0, new_copy());
    let card = group_card(&mut work, "instead", &[copy]);
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 0);
}

#[test]
fn a_reviewer_moving_to_another_harness_beside_a_new_copy_replaces_the_named_choice() {
    let mut work = failed_group(&[named(asking::asks("opencode", "files-only"), "reviewer")]);
    let moved = named(asking::assign("fake"), "reviewer");
    let moved = replacing(&work, 0, 0, moved);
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
    let retries = [
        replacing(&work, 0, 0, reader.clone()),
        replacing(&work, 0, 1, reader.clone()),
    ];
    let mut request = asking::request("retry", &retries);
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
    let mut assignments = vec![
        replacing(work, 1, 0, writer),
        replacing(work, 0, 2, named(experiment(), "reviewer")),
    ];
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
    assert_eq!(
        work.text(
            &format!(
                "SELECT retry.id FROM {chains} WHERE original.id=?1
                 AND original.system_copy IS NOT NULL AND retry.system_copy IS NOT NULL
                 AND original.replaced_turn IS NULL AND retry.replaced_turn IS NULL"
            ),
            assignments[1]["replaces_task"].as_str().unwrap(),
        ),
        given["tasks"][1]["task"]
    );
    let ordinary = format!("{chains} WHERE original.system_copy IS NULL AND retry.system_copy IS NULL");
    let equal = work
        .pair
        .count(&format!("{ordinary} AND original.replaced_turn IS retry.replaced_turn"));
    let retired = work.pair.count(&format!(
        "{ordinary} AND original.replaced_turn=3 AND retry.replaced_turn=3"
    ));
    let kept = work.pair.count(&format!(
        "{ordinary} AND original.replaced_turn IS NULL AND retry.replaced_turn IS NULL"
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
        ("files-only", true, true),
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
    let writer = replacing(&work, 1, 0, writer);
    let system = replacing(&work, 0, 2, system);
    let card = group_card(&mut work, "replace", &[writer.clone(), system.clone()]);
    let given = allow_group(&mut work, &card);
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, writer["model"].as_str().unwrap());
    work.finishes(child, 1);
    finish_experiment(&mut work, &given["tasks"][1], &system);
    finish_report(&mut work, 3);
    check_reviewer_limit(&mut work);
}

#[test]
fn replacing_both_failed_retries_retires_each_chain_with_its_own_writer() {
    let mut work = twin_retry_group("files-only", false);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let assignments = [
        replacing(&work, 1, 1, writer.clone()),
        replacing(&work, 1, 0, writer),
        replacing(&work, 0, 2, named(experiment(), "reviewer")),
    ];
    let card = group_card(&mut work, "replace-both", &assignments);
    let given = allow_group(&mut work, &card);
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    assert_eq!(given["tasks"][1]["access"], "parent", "{given}");
    assert!(given["tasks"][2]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 0, "{}", card["detail"]);
    assert_eq!(
        work.pair.count(
            "tasks original JOIN meta retry ON retry.key='task_retry:'||original.id
             JOIN tasks failed ON failed.id=retry.value AND failed.state='failed'
             JOIN meta first ON first.key='task_replaced_by:'||original.id
             JOIN meta next ON next.key='task_replaced_by:'||failed.id AND next.value=first.value
             JOIN tasks writer ON writer.id=next.value WHERE writer.position=1-original.position"
        ),
        2
    );
}

#[test]
fn a_writer_cannot_reuse_a_task_whose_retry_succeeded() {
    let mut work = twin_retry_group("files-only", true);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let assignments = [replacing(&work, 1, 0, writer.clone()), replacing(&work, 0, 1, writer)];
    let before = asking::tasks(&work.pair);
    let result = asking::reply(&mut work.pair, asking::request("replace-both", &assignments));
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(asking::tasks(&work.pair), before);
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
}

#[test]
fn a_new_copy_can_replace_a_failed_reader_after_a_successful_copy_retry() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let copy = named(new_copy(), "reviewer");
    let mut work = failed_group(&[reader, copy.clone()]);
    let mut request = asking::request("retry-copy", &[replacing(&work, 0, 1, copy.clone())]);
    request["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, request));
    finish_experiment(&mut work, &given["tasks"][0], &copy);
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 1);
    let copy = replacing(&work, 0, 0, copy);
    let card = group_card(&mut work, "instead", &[copy]);
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 0, "{}", card["detail"]);
}

#[test]
fn a_copy_retried_on_the_same_turn_cannot_claim_a_new_copy_as_a_retry() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let copy = named(new_copy(), "reviewer");
    let mut work = failed_group(&[reader, copy.clone()]);
    let retry = replacing(&work, 0, 1, copy.clone());
    let first = group_card(&mut work, "first", &[retry, asking::assign("fake")]);
    let given = allow_group(&mut work, &first);
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 1);
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    let copy = replacing(&work, 0, 0, copy);
    let second = group_card(&mut work, "second", &[copy]);
    let given = allow_group(&mut work, &second);
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 0, "{}", second["detail"]);
}

fn role_revision_keeps_limit(instance: &str, reader_role: &str) {
    let reader = named(asking::asks("opencode", "files-only"), reader_role);
    let system = named(
        with(instance, &json!({"access":"parent","workspace":{"type":"system_copy"}})),
        "reviewer",
    );
    let mut work = failed_group(&[reader, system.clone()]);
    roles::use_home(&mut work.pair);
    roles::save(
        &mut work.pair,
        "global/roles/reviewer.md",
        "Check each figure twice.",
        None,
    );
    let assignments = [replacing(&work, 0, 1, system), asking::assign("fake")];
    let card = group_card(&mut work, "again", &assignments);
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(standing_limits(&work), 1, "{}", card["detail"]);
    let sibling = given["tasks"][1]["child"].as_str().unwrap();
    work.opens(sibling, 1, assignments[1]["model"].as_str().unwrap());
    work.finishes(sibling, 1);
    finish_experiment(&mut work, &given["tasks"][0], &assignments[0]);
    finish_report(&mut work, 2);
    let writer = named(asking::asks("opencode", "parent"), reader_role);
    let writer = replacing(&work, 0, 0, writer);
    let card = replacement(&mut work, writer);
    assert!(
        card["detail"]
            .as_str()
            .unwrap()
            .contains("more than you chose for it: Files only"),
        "{card}"
    );
}

#[test]
fn a_role_revision_keeps_the_unassigned_reader_limit_beside_a_repeated_copy() {
    role_revision_keeps_limit("codex", "reviewer");
    role_revision_keeps_limit("opencode", "researcher");
}

#[test]
fn a_new_system_copy_with_a_different_role_or_target_replaces_the_failed_reader() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    for previous in [named(experiment(), "reviewer"), named(new_copy(), "researcher")] {
        let mut work = failed_group(&[reader.clone(), previous.clone()]);
        let copy = replacing(&work, 0, 0, named(new_copy(), "reviewer"));
        let card = group_card(&mut work, "instead", &[copy]);
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
        assert_eq!(standing_limits(&work), 0, "{previous} {}", card["detail"]);
    }
}

fn check_refused_reader(access: &str, with_role: bool, copy_role: &str, start: Value) {
    let mut reader = asking::asks("opencode", access);
    let mut unavailable = with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}}));
    if with_role {
        reader = named(reader, "reviewer");
        unavailable = named(unavailable, "reviewer");
    }
    for reverse in [false, true] {
        let mut initial = [reader.clone(), named(experiment(), copy_role)];
        if reverse {
            initial.reverse();
        }
        for refused in [0, 1] {
            let mut work = failed_group(&initial);
            let at = usize::from(reverse);
            let mut assignments = [
                replacing(&work, 0, at, unavailable.clone()),
                replacing(&work, 0, 1 - at, start.clone()),
            ];
            assignments.swap(0, refused);
            approve_choices(&mut work, "move", &assignments, Some(refused));
            let source = assignments[refused]["replaces_task"].as_str().unwrap();
            assert_eq!(
                work.text(
                    "SELECT replaces_task FROM tasks WHERE state='refused' AND replaces_task=?1",
                    source
                ),
                source
            );
            finish_report(&mut work, 2);
            assert_eq!(
                work.pair
                    .count("tasks WHERE system_copy IS NULL AND state='failed' AND replaced_turn IS NULL"),
                1
            );
            assert_eq!(
                work.pair
                    .count("tasks WHERE system_copy IS NOT NULL AND replaced_turn=2"),
                1
            );
            if !with_role {
                ask_for_more(&mut work);
            }
            let retry = asking::request("retry", &[replacing(&work, 0, at, reader.clone())]);
            let given = asking::receipt(&asking::reply(&mut work.pair, retry));
            assert_eq!(given["tasks"][0]["access"], access, "{given}");
            assert_eq!(
                work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", source),
                given["tasks"][0]["task"]
            );
            assert_eq!(
                work.pair
                    .count("tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE t.system_copy IS NULL"),
                1
            );
        }
    }
}

#[test]
fn moving_a_researcher_out_of_its_copy_keeps_the_refused_reviewers_retry() {
    for access in ["parent", "files-only"] {
        let moved = named(asking::asks("opencode", "parent"), "researcher");
        check_refused_reader(access, true, "researcher", moved);
    }
}

#[test]
fn moving_a_researcher_out_of_its_copy_keeps_the_unnamed_readers_limit() {
    for access in ["parent", "files-only"] {
        let moved = named(asking::asks("opencode", access), "researcher");
        check_refused_reader("files-only", false, "researcher", moved);
    }
}

#[test]
fn a_new_role_on_the_same_target_preserves_the_refused_reader() {
    for with_role in [true, false] {
        let extra = named(asking::asks("opencode", "parent"), "implementer");
        check_refused_reader("files-only", with_role, "researcher", extra);
    }
    check_refused_reader("files-only", true, "researcher", asking::asks("opencode", "files-only"));
}

#[test]
fn a_refused_unnamed_system_copy_keeps_the_unnamed_readers_limit() {
    let plain = asking::asks("opencode", "files-only");
    let mut work = failed_group(&[plain, named(experiment(), "reviewer")]);
    let mut dependent = experiment();
    dependent["after"] = json!([1]);
    let dependent = replacing(&work, 0, 0, dependent);
    approve_choices(&mut work, "partial", &[asking::assign("fake"), dependent], Some(1));
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 1);
    ask_for_more(&mut work);
}

#[test]
fn two_starts_keep_the_refused_researcher_when_the_reviewer_had_both_placements() {
    let reader = named(asking::asks("opencode", "files-only"), "researcher");
    let reviewer = named(asking::asks("opencode", "files-only"), "reviewer");
    let copy = named(experiment(), "reviewer");
    let initial = [reader, reviewer, copy];
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let extra = named(asking::asks("opencode", "parent"), "implementer");
    let unavailable = named(refused_trials()[1].clone(), "researcher");
    for reverse in [false, true] {
        let mut work = failed_group(&initial);
        let mut choices = [
            replacing(&work, 0, 1, writer.clone()),
            replacing(&work, 0, 2, extra.clone()),
            replacing(&work, 0, 0, unavailable.clone()),
        ];
        if reverse {
            choices.swap(0, 1);
        }
        approve_choices(&mut work, "change", &choices, Some(2));
        finish_report(&mut work, 2);
        check_remaining_member(&mut work, "Role", "researcher", "files-only", (0, 0));
    }
}

#[test]
fn an_extra_role_keeps_the_refused_reviewers_ordinary_retry_when_both_choices_name_the_reviewer() {
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    check_refused_reader("files-only", true, "reviewer", other);
}

#[test]
fn an_unnamed_reader_cannot_take_the_refused_reviewers_ordinary_retry() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    for copy in [experiment(), named(experiment(), "reviewer")] {
        let mut work = failed_group(&[reader.clone(), copy.clone()]);
        let plain = asking::asks("opencode", "files-only");
        let plain = replacing(&work, 0, 1, plain);
        let missing = replacing(&work, 0, 0, refused_trials()[1].clone());
        let card = group_card(&mut work, "partial", &[plain.clone(), missing]);
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
        fail(&mut work, &given["tasks"][0], plain["model"].as_str().unwrap());
        finish_report(&mut work, 2);
        if copy["role"].is_string() {
            let copy = replacing(&work, 0, 1, copy);
            let reply = asking::reply(&mut work.pair, asking::request("try-copy", &[copy]));
            assert_eq!(reply["ok"], false, "{reply}");
        }
        let retry = asking::request("ordinary", &[replacing(&work, 0, 0, reader.clone())]);
        let given = asking::receipt(&asking::reply(&mut work.pair, retry));
        assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
        assert_eq!(
            work.pair.count(
                "tasks t JOIN meta m ON m.key='task_retry:'||t.id JOIN task_groups g ON t.group_id=g.id
                 WHERE t.system_copy IS NULL AND g.parent_turn=1"
            ),
            1
        );
    }
}

#[test]
fn a_single_unnamed_reader_keeps_its_limit_when_only_the_new_role_can_start() {
    let plain = asking::asks("opencode", "files-only");
    let mut work = failed_group(&[plain]);
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    let refused = with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}}));
    let refused = replacing(&work, 0, 0, refused);
    approve_choices(&mut work, "partial", &[other, refused], Some(1));
    finish_report(&mut work, 2);
    ask_for_more(&mut work);
}

fn as_reviewer(choice: Value, has_role: bool) -> Value {
    if has_role { named(choice, "reviewer") } else { choice }
}

fn missing_reviewer_for_test(has_role: bool) -> Value {
    as_reviewer(
        with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
        has_role,
    )
}

fn still_reporting_reader(has_role: bool) -> (Working, String) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    let parent = work.parent.clone();
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":parent,"turn":1,"key":"first","report":"group",
            "assignments":[reader.clone(), named(asking::asks("opencode", "parent"), "implementer")]}),
    );
    fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
    let source = given["tasks"][0]["task"].as_str().unwrap().to_owned();
    let implementer = given["tasks"][1]["child"].as_str().unwrap();
    work.opens(implementer, 1, reader["model"].as_str().unwrap());
    work.finishes(implementer, 1);
    finish_report(&mut work, 1);
    (work, source)
}

#[test]
fn a_retired_reader_is_not_displaced_again_when_a_later_card_has_no_reviewer() {
    for has_role in [true, false] {
        let (mut work, source) = still_reporting_reader(has_role);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let researcher = named(asking::asks("opencode", "files-only"), "researcher");
        let writer = replacing(&work, 0, 0, writer);
        let first = group_card(&mut work, "one", &[writer.clone(), researcher.clone()]);
        approve_writers(&mut work, &first, &[writer.clone(), researcher.clone()]);
        assert_eq!(work.text(
            "SELECT CAST(EXISTS (SELECT 1 FROM meta r JOIN tasks n ON n.id=r.value JOIN task_groups o ON o.id=n.group_id
             JOIN tasks t ON r.key='task_replaced_by:'||t.id WHERE t.id=?1 AND o.parent_turn=t.replaced_turn) AS TEXT)",
            &source,
        ), "1");
        finish_report(&mut work, 2);
        let missing = missing_reviewer_for_test(has_role);
        let researcher_model = researcher["model"].as_str().unwrap();
        let mut request = asking::request("two", &[researcher.clone(), missing]);
        request["report"] = json!("group");
        let given = asking::receipt(&asking::reply(&mut work.pair, request));
        let child = given["tasks"][0]["child"].as_str().unwrap();
        work.opens(child, 1, researcher_model);
        work.finishes(child, 1);
        finish_report(&mut work, 3);
        asking::ask_before(&mut work.pair);
        let default = as_reviewer(asking::assign("opencode"), has_role);
        let card = group_card(&mut work, "default", &[default]);
        let given = allow_group(&mut work, &card);
        assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    }
}

fn continue_after_parent_turn(work: &mut Working, turn: u64) {
    let parent = work.parent.clone();
    work.finishes(&parent, turn);
    if work.pair.count(&format!("turns WHERE thread_id='{parent}'")) == turn as i64 {
        let sent = by_person(&mut work.pair, &json!({"op":"send","thread":parent,"text":"Go on."}));
        assert!(sent["reply"] == "sent" || sent["reply"] == "queued", "{sent}");
    }
    work.prompt_in(&parent, turn + 1).unwrap();
    refresh_parent(&mut work.pair);
}

fn open_reporting_group(has_role: bool) -> (Working, String) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    let parent = work.parent.clone();
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":parent,"turn":1,"key":"first","report":"group",
            "assignments":[reader.clone(), named(asking::asks("opencode", "parent"), "implementer")]}),
    );
    fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
    let source = given["tasks"][0]["task"].as_str().unwrap().to_owned();
    let implementer = given["tasks"][1]["child"].as_str().unwrap();
    work.opens(implementer, 1, reader["model"].as_str().unwrap());
    continue_after_parent_turn(&mut work, 1);
    (work, source)
}

fn approve_reporting_group(work: &mut Working, key: &str, assignments: &[Value]) {
    let card = group_card(work, key, assignments);
    let given = if card["ok"] == true {
        asking::receipt(&card)
    } else {
        allow_group(work, &card)
    };
    for (task, assignment) in given["tasks"].as_array().unwrap().iter().zip(assignments) {
        if let Some(child) = task["child"].as_str() {
            work.opens(child, 1, assignment["model"].as_str().unwrap());
            work.finishes(child, 1);
        }
    }
}

fn start_reporting_group(work: &mut Working, key: &str, assignments: &[Value]) {
    let mut request = asking::request(key, assignments);
    request["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, request));
    for (task, assignment) in given["tasks"].as_array().unwrap().iter().zip(assignments) {
        if let Some(child) = task["child"].as_str() {
            work.opens(child, 1, assignment["model"].as_str().unwrap());
            work.finishes(child, 1);
        }
    }
}

#[test]
fn a_later_refusal_does_not_restore_a_retired_readers_limit_while_the_group_reports() {
    for has_role in [true, false] {
        let (mut work, source) = open_reporting_group(has_role);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let researcher = asking::asks("opencode", "files-only");
        let writer = replacing(&work, 0, 0, writer);
        approve_reporting_group(&mut work, "one", &[writer, researcher.clone()]);
        assert_eq!(
            work.text("SELECT CAST(replaced_turn AS TEXT) FROM tasks WHERE id=?1", &source,),
            "2"
        );
        continue_after_parent_turn(&mut work, 2);
        start_reporting_group(&mut work, "two", &[researcher, asking::assign("fake")]);
        start_reporting_group(
            &mut work,
            "three",
            &[asking::assign("fake"), missing_reviewer_for_test(has_role)],
        );
        assert_eq!(
            work.pair
                .count("meta WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit'"),
            0
        );
    }
}

fn ask_for_another_target(work: &mut Working) {
    let before = asking::tasks(&work.pair);
    let card = asking::card(&mut work.pair, asking::request("elsewhere", &[asking::assign("fake")]));
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), before);
}

#[test]
fn moving_into_a_system_copy_keeps_the_refused_ordinary_retry() {
    for has_role in [true, false] {
        let ordinary = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let copy = as_reviewer(experiment(), has_role);
        let missing = as_reviewer(
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
            has_role,
        );
        let mut initial = [ordinary.clone(), named(experiment(), "researcher")];
        for start in [0, 1] {
            let mut work = failed_group(&initial);
            let mut assignments = [
                replacing(&work, 0, 1 - start, copy.clone()),
                replacing(&work, 0, start, missing.clone()),
            ];
            assignments.swap(0, start);
            let card = group_card(&mut work, "partial", &assignments);
            let given = allow_group(&mut work, &card);
            assert!(given["tasks"][1 - start]["refusal"].is_string(), "{given}");
            finish_experiment(&mut work, &given["tasks"][start], &copy);
            finish_report(&mut work, 2);
            ask_for_another_target(&mut work);
            let retry = asking::request("retry", &[replacing(&work, 0, start, ordinary.clone())]);
            let given = asking::receipt(&asking::reply(&mut work.pair, retry));
            assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
            assert_eq!(
                work.pair
                    .count("tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE t.system_copy IS NULL"),
                1
            );
            initial.reverse();
        }
    }
}

fn refused_copy_retry(has_role: bool, moved: bool, access: &str) {
    let copy = as_reviewer(experiment(), has_role);
    let plain = asking::asks("opencode", access);
    let researcher = named(plain.clone(), "researcher");
    let ordinary = as_reviewer(plain, has_role);
    let (reader, start) = if moved {
        (researcher, ordinary)
    } else {
        (ordinary, researcher)
    };
    let mut work = failed_group(&[reader, copy.clone()]);
    let mut dependent = copy.clone();
    dependent["after"] = json!([1]);
    let missing = with("fake", &json!({"workspace":{"type":"copy"}}));
    let dependent = replacing(&work, 0, 1, dependent);
    let start = replacing(&work, 0, 0, start);
    let card = group_card(&mut work, "partial", &[missing, dependent, start.clone()]);
    assert!(
        card["detail"].as_str().unwrap().contains("waits for assignment 1"),
        "{card}"
    );
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let child = given["tasks"][2]["child"].as_str().unwrap();
    work.opens(child, 1, start["model"].as_str().unwrap());
    work.finishes(child, 1);
    finish_report(&mut work, 2);
    assert_eq!(
        work.pair
            .count("tasks WHERE system_copy IS NOT NULL AND state='failed' AND replaced_turn IS NULL"),
        1
    );
    if moved {
        ask_for_another_target(&mut work);
    } else {
        ask_for_more(&mut work);
    }
    let mut retry = asking::request("retry-copy", &[replacing(&work, 0, 1, copy.clone())]);
    retry["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, retry));
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(
        work.pair
            .count("tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE t.system_copy IS NOT NULL"),
        1
    );
    if !moved {
        finish_experiment(&mut work, &given["tasks"][0], &copy);
        finish_report(&mut work, 3);
        ask_for_more(&mut work);
        let again = asking::reply(&mut work.pair, asking::request("extra-copy", &[copy]));
        refused(&again, "permission to edit");
    }
}

#[test]
fn moving_to_the_folder_keeps_the_refused_copy_retry() {
    for has_role in [true, false] {
        for access in ["files-only", "parent"] {
            refused_copy_retry(has_role, true, access);
        }
    }
}

#[test]
fn a_readers_limit_survives_the_separately_approved_copy_retry() {
    for has_role in [true, false] {
        refused_copy_retry(has_role, false, "files-only");
    }
}

fn move_beside_refusals(work: &mut Working, reader: &Value, copy: &Value, moved: Value, turn: u64) {
    let mut missing = reader.clone();
    missing["access"] = json!("parent");
    missing["workspace"] = json!({"type":"copy"});
    let mut dependent = copy.clone();
    dependent["after"] = json!([1]);
    let card = group_card(work, "partial", &[missing, dependent, moved.clone()]);
    let given = allow_group(work, &card);
    assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let task = &given["tasks"][2];
    if moved["workspace"]["type"] == "system_copy" {
        finish_experiment(work, task, &moved);
    } else {
        let child = task["child"].as_str().unwrap();
        work.opens(child, 1, moved["model"].as_str().unwrap());
        work.finishes(child, 1);
    }
    finish_report(work, turn);
}

#[test]
fn changing_a_reviewers_placement_keeps_the_refused_researchers_retry() {
    let reader = named(asking::asks("opencode", "files-only"), "researcher");
    let copy = named(experiment(), "reviewer");
    let mut work = failed_group(&[reader.clone(), copy.clone()]);
    let moved = named(asking::asks("opencode", "files-only"), "reviewer");
    let reader = replacing(&work, 0, 0, reader);
    let moved = replacing(&work, 0, 1, moved);
    move_beside_refusals(&mut work, &reader, &copy, moved, 2);
    assert_eq!(standing_limits(&work), 1);
    let retry = asking::reply(&mut work.pair, asking::request("retry-reader", &[reader]));
    let given = asking::receipt(&retry);
    assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
    assert_eq!(
        work.pair
            .count("tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE t.system_copy IS NULL"),
        1
    );
}

#[test]
fn a_wider_grant_for_a_displaced_reader_ends_with_the_assignment() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut work = failed_group(&[reader]);
        let start = named(asking::asks("opencode", "files-only"), "researcher");
        let missing = as_reviewer(
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
            has_role,
        );
        let missing = replacing(&work, 0, 0, missing);
        approve_choices(&mut work, "partial", &[start, missing], Some(1));
        finish_report(&mut work, 2);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let card = group_card(&mut work, "write", std::slice::from_ref(&writer));
        assert!(
            card["detail"]
                .as_str()
                .unwrap()
                .contains("more than you chose for it: Files only"),
            "{card}"
        );
        let given = allow_group(&mut work, &card);
        assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
        fail(&mut work, &given["tasks"][0], writer["model"].as_str().unwrap());
        finish_report(&mut work, 3);
        if has_role {
            check_reviewer_limit(&mut work);
        } else {
            ask_for_more(&mut work);
        }
    }
}

fn kept_reader(has_role: bool) -> Working {
    kept_beside(has_role, experiment())
}

fn kept_beside(has_role: bool, second: Value) -> Working {
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let mut work = failed_group(&[reader, as_reviewer(second, has_role)]);
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    let missing = as_reviewer(
        with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
        has_role,
    );
    let other = replacing(&work, 0, 1, other);
    let missing = replacing(&work, 0, 0, missing);
    approve_choices(&mut work, "partial", &[other, missing], Some(1));
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 1);
    work
}

fn approve_writers(work: &mut Working, card: &Value, writers: &[Value]) {
    assert!(
        card["detail"]
            .as_str()
            .unwrap()
            .contains("more than you chose for it: Files only"),
        "{card}"
    );
    let given = allow_group(work, card);
    for (task, choice) in given["tasks"].as_array().unwrap().iter().zip(writers) {
        let child = task["child"].as_str().unwrap();
        work.opens(child, 1, choice["model"].as_str().unwrap());
        work.finishes(child, 1);
    }
}

fn check_reader_replaced(work: &mut Working, writer: Value, limits: i64) {
    finish_report(work, 3);
    assert_eq!(standing_limits(work), 0);
    assert_eq!(
        work.pair.count(
            "tasks held JOIN meta m ON m.key='message_member:'||held.id
             JOIN tasks original ON original.id=m.value->>'$.kept'
             WHERE held.replaced_turn=3 AND original.replaced_turn=3"
        ),
        limits
    );
    let reply = asking::reply(&mut work.pair, asking::request("after-approval", &[writer]));
    assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "parent", "{reply}");
}

#[test]
fn replacing_a_kept_reader_clears_its_limit_when_a_teammate_took_the_other_choice() {
    for has_role in [true, false] {
        for other in [experiment(), asking::asks("opencode", "files-only")] {
            let mut work = kept_beside(has_role, other);
            let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
            let mut choices = vec![replacing(&work, 0, 0, writer.clone())];
            if !has_role {
                choices.push(asking::assign("fake"));
            }
            approve_choices(&mut work, "replace", &choices, None);
            check_reader_replaced(&mut work, writer, 1);
        }
    }
}

#[test]
fn replacing_a_kept_reader_and_approving_a_teammate_can_overlap_in_either_order() {
    for reader_first in [true, false] {
        let mut work = kept_reader(false);
        let before = asking::tasks(&work.pair);
        let writers = [
            replacing(&work, 0, 0, asking::asks("opencode", "parent")),
            asking::assign("fake"),
        ];
        let card = group_card(&mut work, "write", &writers);
        let pair = &mut work.pair;
        let peer = if reader_first {
            assert_eq!(pair.answer(&card, "once")["reply"], "ok");
            begin_other(pair, asking::assign("fake"))
        } else {
            let peer = begin_other(pair, asking::assign("fake"));
            assert_eq!(pair.answer(&card, "once")["reply"], "ok");
            peer
        };
        let replies = catalog::project_replies(&mut pair.service, &mut pair.log, 2);
        assert_eq!((replies[0].peer_id, replies[1].peer_id), (TOOL, peer));
        assert_eq!(asking::receipt(&replies[0].message)["tasks"][0]["access"], "parent");
        asking::receipt(&replies[1].message);
        assert_eq!(asking::tasks(pair), before + 3);
    }
}

#[test]
fn replacing_a_kept_reader_after_a_teammate_starts_still_clears_the_limit() {
    let mut work = kept_reader(false);
    let writer = asking::asks("opencode", "parent");
    let writers = [replacing(&work, 0, 0, writer.clone()), asking::assign("fake")];
    let card = group_card(&mut work, "write", &writers);
    let pair = &mut work.pair;
    let peer = begin_other(pair, asking::assign("fake"));
    let other = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, peer));
    let child = other["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, MODEL);
    work.finishes(child, 1);
    approve_writers(&mut work, &card, &writers);
    check_reader_replaced(&mut work, writer, 1);
}

#[test]
fn approving_another_role_on_the_same_target_keeps_the_refused_readers_limit() {
    for has_role in [true, false] {
        let mut work = kept_reader(has_role);
        let researcher = named(asking::asks("opencode", "parent"), "researcher");
        approve_choices(&mut work, "other", &[researcher], None);
        finish_report(&mut work, 3);
        if has_role {
            check_reviewer_limit(&mut work);
        } else {
            ask_for_more(&mut work);
        }
    }
}

#[test]
fn a_skipped_member_write_cannot_admit_a_partial_replacement() {
    for key in ["task_replaced_by:", "task_role:", "message_member:"] {
        let reader = named(asking::asks("opencode", "files-only"), "reviewer");
        let mut work = failed_group(&[reader, named(experiment(), "reviewer")]);
        let before = asking::tasks(&work.pair);
        let links = format!("meta WHERE key GLOB '{key}*'");
        let original = work.pair.count(&links);
        let choices = if key == "message_member:" {
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            vec![
                replacing(&work, 0, 1, other),
                replacing(&work, 0, 0, missing_reviewer_for_test(true)),
            ]
        } else {
            vec![replacing(
                &work,
                0,
                0,
                named(asking::asks("opencode", "parent"), "reviewer"),
            )]
        };
        let card = group_card(&mut work, "replace", &choices);
        work.pair
            .db
            .execute_batch(&format!(
                "CREATE TRIGGER skip_link BEFORE INSERT ON meta WHEN NEW.key GLOB '{key}*'
                 BEGIN SELECT RAISE(IGNORE); END;"
            ))
            .unwrap();
        assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
        nothing_admitted(&mut work, before);
        assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
        assert_eq!(work.pair.count(&links), original);
        work.pair.db.execute_batch("DROP TRIGGER skip_link").unwrap();
        let card = group_card(&mut work, "fresh", &choices);
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][0]["child"].is_string(), "{given}");
        assert!(work.pair.count(&links) > original);
    }
}

#[test]
fn replacing_a_kept_reader_requires_its_saved_limit_to_match_at_admission() {
    let mut work = kept_reader(true);
    let before = asking::tasks(&work.pair);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let writer = replacing(&work, 0, 0, writer);
    let card = group_card(&mut work, "write", &[writer]);
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let changed = work
        .pair
        .db
        .execute(
            "UPDATE meta SET value=json_remove(value,'$.kept')
         WHERE key GLOB 'message_member:*' AND value->>'$.kept' IS NOT NULL",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    nothing_admitted(&mut work, before);
    assert_eq!(standing_limits(&work), 1);
}

#[test]
fn replacing_the_middle_member_preserves_the_two_refused_assignments() {
    for has_role in [true, false] {
        let read = asking::asks("opencode", "files-only");
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let reviewer = as_reviewer(experiment(), has_role);
        let ordinary = named(read.clone(), "researcher");
        let system = named(experiment(), "researcher");
        for (reader, copy, extra, moved) in [
            (
                ordinary.clone(),
                reviewer.clone(),
                ordinary,
                as_reviewer(read, has_role),
            ),
            (writer, system.clone(), system, reviewer),
        ] {
            let mut initial = [reader.clone(), extra, copy.clone()];
            for at in [0, 2] {
                let mut work = failed_group(&initial);
                let reader = replacing(&work, 0, at, reader.clone());
                let copy = replacing(&work, 0, 2 - at, copy.clone());
                let moved = replacing(&work, 0, 1, moved.clone());
                move_beside_refusals(&mut work, &reader, &copy, moved, 2);
                assert_eq!(
                    work.pair
                        .count("tasks WHERE system_copy IS NULL AND state='failed' AND replaced_turn IS NULL"),
                    1
                );
                assert_eq!(
                    work.pair
                        .count("tasks WHERE system_copy IS NOT NULL AND state='failed' AND replaced_turn IS NULL"),
                    1
                );
                let retry = asking::request("retry", &[reader.clone(), copy]);
                let given = asking::receipt(&asking::reply(&mut work.pair, retry));
                assert_eq!(given["tasks"][0]["access"], reader["access"], "{given}");
                assert!(given["tasks"][1]["system_copy"].is_object(), "{given}");
                assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
                initial.reverse();
            }
        }
    }
}

#[test]
fn changing_a_reviewers_placement_keeps_the_researchers_failed_retry() {
    let reader = named(asking::asks("opencode", "files-only"), "researcher");
    let copy = named(experiment(), "reviewer");
    let mut work = failed_group(&[reader.clone(), copy.clone()]);
    let mut retry = asking::request("retry", &[replacing(&work, 0, 0, reader.clone())]);
    retry["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, retry));
    fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
    finish_report(&mut work, 2);
    let moved = named(asking::asks("opencode", "files-only"), "reviewer");
    let reader = replacing(&work, 1, 0, reader);
    let moved = replacing(&work, 0, 1, moved);
    move_beside_refusals(&mut work, &reader, &copy, moved, 3);
    assert_eq!(standing_limits(&work), 2);
    assert_eq!(
        work.pair
            .count("tasks WHERE system_copy IS NOT NULL AND replaced_turn=3"),
        1
    );
}

#[test]
fn two_refused_researchers_keep_both_chains_beside_a_new_role() {
    let reader = named(asking::asks("opencode", "files-only"), "researcher");
    let copy = named(experiment(), "reviewer");
    let mut work = failed_group(&[reader.clone(), copy, reader.clone()]);
    let missing = named(refused_trials()[1].clone(), "researcher");
    let start = named(asking::asks("opencode", "parent"), "implementer");
    let choices = [
        replacing(&work, 0, 0, missing.clone()),
        replacing(&work, 0, 2, missing),
        replacing(&work, 0, 1, start.clone()),
    ];
    let card = group_card(&mut work, "partial", &choices);
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let child = given["tasks"][2]["child"].as_str().unwrap();
    work.opens(child, 1, start["model"].as_str().unwrap());
    work.finishes(child, 1);
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 2);
    assert_eq!(
        work.pair.count(
            "(SELECT DISTINCT value->>'$.kept' FROM meta
              WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit' AND value->>'$.kept' IS NOT NULL)"
        ),
        2
    );
    let retry = asking::request(
        "retry",
        &[replacing(&work, 0, 2, reader.clone()), replacing(&work, 0, 0, reader)],
    );
    let given = asking::receipt(&asking::reply(&mut work.pair, retry));
    assert_eq!(given["tasks"].as_array().unwrap().len(), 2, "{given}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
}

#[test]
fn replacing_a_kept_reader_at_the_same_access_carries_the_limit_to_the_new_choice() {
    for (has_role, revised) in [(false, false), (true, false), (true, true)] {
        let mut work = kept_reader(has_role);
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut choices = vec![replacing(&work, 0, 0, reader)];
        if revised {
            roles::use_home(&mut work.pair);
            roles::save(
                &mut work.pair,
                "global/roles/reviewer.md",
                "Check every number carefully.",
                None,
            );
        } else {
            choices.push(asking::assign("fake"));
        }
        let card = group_card(&mut work, "read", &choices);
        let given = allow_group(&mut work, &card);
        assert_eq!(given["tasks"][0]["access"], "files-only");
        fail(&mut work, &given["tasks"][0], choices[0]["model"].as_str().unwrap());
        if !revised {
            let child = given["tasks"][1]["child"].as_str().unwrap();
            work.opens(child, 1, MODEL);
            work.finishes(child, 1);
        }
        finish_report(&mut work, 3);
        assert_eq!(standing_limits(&work), if revised { 1 } else { 2 });
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let mut wider = vec![replacing(&work, 2, 0, writer.clone())];
        if !has_role {
            wider.push(asking::assign("fake"));
        }
        let card = group_card(&mut work, "write", &wider);
        approve_writers(&mut work, &card, &wider);
        finish_report(&mut work, 4);
        assert_eq!(standing_limits(&work), 0);
        assert_eq!(
            work.pair.count(
                "tasks held JOIN meta m ON m.key='message_member:'||held.id
             WHERE m.value->>'$.claim'='limit' AND held.replaced_turn IS NULL"
            ),
            0
        );
        let reply = asking::reply(&mut work.pair, asking::request("after-approval", &[writer]));
        assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "parent", "{reply}");
    }
}

#[test]
fn replacing_one_kept_reader_clears_the_limits_of_both_refused_members() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let copy = as_reviewer(experiment(), has_role);
        let missing = as_reviewer(
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
            has_role,
        );
        let mut dependent = copy.clone();
        dependent["after"] = json!([2]);
        for (initial, second) in [
            (vec![reader.clone(), reader.clone()], missing.clone()),
            (vec![reader.clone(), copy.clone()], missing.clone()),
            (vec![reader, copy.clone(), copy], dependent),
        ] {
            let mut work = failed_group(&initial);
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            let other = replacing(&work, 0, 1, other);
            let missing = replacing(&work, 0, 0, missing.clone());
            let second = if initial.len() == 3 {
                replacing(&work, 0, 2, second)
            } else {
                second
            };
            let card = group_card(&mut work, "partial", &[other.clone(), missing, second]);
            let given = allow_group(&mut work, &card);
            assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
            assert!(given["tasks"][2]["refusal"].is_string(), "{given}");
            let child = given["tasks"][0]["child"].as_str().unwrap();
            work.opens(child, 1, other["model"].as_str().unwrap());
            work.finishes(child, 1);
            finish_report(&mut work, 2);
            assert_eq!(standing_limits(&work), 1);

            let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
            let mut choices = vec![replacing(&work, 0, 0, writer.clone())];
            if initial.len() == 3 {
                choices.push(replacing(&work, 0, 2, asking::assign("fake")));
            } else if !has_role {
                choices.push(asking::assign("fake"));
            }
            approve_choices(&mut work, "replace", &choices, None);
            check_reader_replaced(&mut work, writer, 2);
        }
    }
}

fn overlapping_reader_replacement(during_checks: bool, replacement_first: bool, with_copy: bool) {
    for has_role in [false, true] {
        for access in ["files-only", "parent"] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut initial = vec![reader];
            if with_copy {
                initial.push(as_reviewer(experiment(), has_role));
            }
            let mut work = failed_group(&initial);
            let replacement = as_reviewer(asking::asks("opencode", access), has_role);
            let replacement = replacing(&work, 0, 0, replacement);
            let first = group_card(&mut work, "reader", &[replacement, asking::assign("fake")]);
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            let missing = as_reviewer(
                with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
                has_role,
            );
            let other = if with_copy {
                replacing(&work, 0, 1, other)
            } else {
                other
            };
            let pair = &mut work.pair;
            let peer = TOOL + 1;
            let second = overlaps::teammate_card(pair, &[other, missing]);
            let (early, late) = if replacement_first {
                ((TOOL, &first), (peer, &second))
            } else {
                ((peer, &second), (TOOL, &first))
            };
            let release = during_checks.then(|| overlaps::hold_approval(pair, late.0, late.1));
            assert_eq!(pair.answer(early.1, "once")["reply"], "ok");
            let earlier = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, early.0));
            let limits = "tasks t JOIN meta m ON m.key='message_member:'||t.id
                WHERE m.value->>'$.claim'='limit' AND t.replaced_turn IS NULL";
            assert_eq!(pair.count(limits), i64::from(!replacement_first));
            if let Some(release) = release {
                release(&mut pair.service);
            } else {
                assert_eq!(pair.answer(late.1, "once")["reply"], "ok");
            }
            let later = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, late.0));
            let (reader, partial) = if replacement_first {
                (earlier, later)
            } else {
                (later, earlier)
            };
            assert!(partial["tasks"][0]["child"].is_string(), "{partial}");
            assert!(partial["tasks"][1]["refusal"].is_string(), "{partial}");
            assert!(reader["tasks"][0]["child"].is_string(), "{reader}");
            assert_eq!(reader["tasks"][0]["access"], access, "{reader}");
            assert_eq!(pair.count(limits), i64::from(access == "files-only"));
        }
    }
}

#[test]
fn replacing_a_reader_also_retires_its_limit_saved_while_the_card_was_open() {
    overlapping_reader_replacement(false, false, true);
}

#[test]
fn replacing_a_reader_also_retires_its_limit_saved_during_folder_checks() {
    overlapping_reader_replacement(true, false, true);
}

#[test]
fn a_later_approval_cannot_restore_a_replaced_readers_limit() {
    overlapping_reader_replacement(false, true, true);
}

#[test]
fn a_later_folder_check_cannot_restore_a_replaced_readers_limit() {
    overlapping_reader_replacement(true, true, true);
}

#[test]
fn replacing_a_single_reader_retires_its_limit_in_either_order() {
    for during_checks in [false, true] {
        for replacement_first in [false, true] {
            overlapping_reader_replacement(during_checks, replacement_first, false);
        }
    }
}

#[test]
fn an_open_replacement_cannot_split_a_new_retry_from_its_reader() {
    for has_role in [false, true] {
        for failed in [false, true] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group(std::slice::from_ref(&reader));
            let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
            let writer = replacing(&work, 0, 0, writer);
            let card = group_card(&mut work, "write", &[writer]);
            let retry = asking::request("retry", &[replacing(&work, 0, 0, reader.clone())]);
            let pair = &mut work.pair;
            let call = tool(pair, "main", "delegate", retry);
            let peer = TOOL + 1;
            let outcome = pair
                .service
                .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
            assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
            let given = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, peer));
            assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
            if failed {
                fail(&mut work, &given["tasks"][0], reader["model"].as_str().unwrap());
            }
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
            let reply = work.pair.next();
            assert_eq!(reply["ok"], false, "{reply}");
            assert_eq!(asking::tasks(&work.pair), 2);
            assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
        }
    }
}

#[test]
fn preparing_a_retry_leaves_an_identical_copy_its_own_retry() {
    let mut work = hold_system_copy_retry(experiment(), experiment());
    let retry = asking::request("twin", &[replacing(&work, 0, 0, experiment())]);
    let pair = &mut work.pair;
    let given = asking::receipt(&asking::reply(pair, retry));
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    pair.service.hold_copies_for_test(false);
    let first = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL + 1));
    assert!(first["tasks"][0]["system_copy"].is_object(), "{first}");
    assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 3);
    assert_eq!(pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
}

#[test]
fn two_identical_experiments_can_retry_together_without_widening_the_readers_access() {
    let reader = asking::asks("opencode", "files-only");
    let mut work = failed_group(&[reader, experiment(), experiment()]);
    let copies = [
        replacing(&work, 0, 2, experiment()),
        replacing(&work, 0, 1, experiment()),
    ];
    let pair = &mut work.pair;
    for ((peer, key), copy) in [(TOOL, "one"), (TOOL + 1, "two")].into_iter().zip(copies) {
        let call = tool(pair, "main", "delegate", asking::request(key, &[copy]));
        let outcome = pair
            .service
            .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        assert!(
            !outcome
                .broadcasts
                .iter()
                .any(|event| event.message["event"] == "request")
        );
    }
    let replies = catalog::project_replies(&mut pair.service, &mut pair.log, 2);
    for reply in replies {
        let given = asking::receipt(&reply.message);
        assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    }
    assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
    assert_eq!(standing_limits(&work), 1);
}

#[test]
fn replacing_a_reader_retires_its_limit_even_after_its_wider_sibling_is_gone() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let mut initial = [reader, writer.clone()];
        for at in [0, 1] {
            let mut work = failed_group(&initial);
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            let missing = as_reviewer(
                with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
                has_role,
            );
            let other = replacing(&work, 0, 1 - at, other);
            let missing = replacing(&work, 0, at, missing);
            approve_choices(&mut work, "partial", &[other, missing], Some(1));
            finish_report(&mut work, 2);
            let held = "tasks t JOIN meta m ON m.key='message_member:'||t.id
                 WHERE m.value->>'$.kept' IS NOT NULL AND t.replaced_turn IS NULL";
            assert_eq!(work.pair.count(held), 1);
            let writer = replacing(&work, 0, at, writer.clone());
            approve_choices(&mut work, "replace", &[writer, asking::assign("fake")], None);
            assert_eq!(work.pair.count(held), 0);
            initial.reverse();
        }
    }
}

#[test]
fn a_researcher_retry_leaves_the_refused_experiments_ordinary_reader_protected() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut copy = as_reviewer(experiment(), has_role);
        let other = named(asking::asks("opencode", "files-only"), "researcher");
        let mut work = failed_group(&[reader, copy.clone(), other.clone()]);
        copy["after"] = json!([1]);
        let unavailable = with("fake", &json!({"workspace":{"type":"copy"}}));
        let copy = replacing(&work, 0, 1, copy);
        let other = replacing(&work, 0, 2, other);
        let card = group_card(&mut work, "partial", &[unavailable, copy, other.clone()]);
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
        let child = given["tasks"][2]["child"].as_str().unwrap();
        work.opens(child, 1, other["model"].as_str().unwrap());
        work.finishes(child, 1);
        finish_report(&mut work, 2);
        asking::ask_before(&mut work.pair);
        let choice = as_reviewer(asking::assign("opencode"), has_role);
        let card = group_card(&mut work, "default", &[choice]);
        let given = allow_group(&mut work, &card);
        assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
    }
}

#[test]
fn a_refused_dependent_leaves_the_system_copy_retry_for_an_independent_start() {
    for has_role in [false, true] {
        for dependent_first in [true, false] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let copy = as_reviewer(experiment(), has_role);
            let mut work = failed_group(&[reader, copy.clone()]);
            let missing = with("fake", &json!({"workspace":{"type":"copy"}}));
            let mut dependent = copy.clone();
            dependent["after"] = json!([1]);
            let mut choices = [missing, dependent, replacing(&work, 0, 1, copy)];
            if !dependent_first {
                choices.swap(1, 2);
            }
            let card = group_card(&mut work, "retry", &choices);
            let given = allow_group(&mut work, &card);
            let tasks = &given["tasks"];
            let (blocked, independent) = if dependent_first { (1, 2) } else { (2, 1) };
            assert!(tasks[0]["refusal"].is_string(), "{given}");
            assert!(tasks[blocked]["refusal"].is_string(), "{given}");
            assert!(tasks[independent]["system_copy"].is_object(), "{given}");
            assert!(tasks[independent]["child"].is_string(), "{given}");
            assert_eq!(standing_limits(&work), 1);
        }
    }
}

#[test]
fn an_unnamed_parent_replaces_an_unnamed_files_only_reader() {
    let reader = asking::asks("opencode", "files-only");
    let mut work = failed_group(std::slice::from_ref(&reader));
    let writer = asking::asks("opencode", "parent");
    let writer = replacing(&work, 0, 0, writer);
    let card = group_card(&mut work, "write-probe", &[writer]);
    let given = allow_group(&mut work, &card);
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0, "{given}");
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 1, "{given}");
}

#[test]
fn a_same_turn_retry_keeps_the_access_of_the_writer_approved_in_place() {
    for has_role in [false, true] {
        for linked in [false, true] {
            for explicit in [true, false] {
                let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
                let mut work = if linked {
                    kept_reader(has_role)
                } else {
                    failed_group(&[reader])
                };
                let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
                let writer = replacing(&work, 0, 0, writer);
                let card = group_card(&mut work, "replace", std::slice::from_ref(&writer));
                let given = allow_group(&mut work, &card);
                let task = &given["tasks"][0];
                assert_eq!(task["access"], "parent", "{given}");
                fail(&mut work, task, writer["model"].as_str().unwrap());
                let mut retry = if explicit {
                    writer
                } else {
                    as_reviewer(asking::assign("opencode"), has_role)
                };
                retry["replaces_task"] = task["task"].clone();
                let reply = asking::reply(&mut work.pair, asking::request("retry", &[retry]));
                let given = asking::receipt(&reply);
                assert_eq!(
                    given["tasks"][0]["access"], "parent",
                    "role={has_role} linked={linked} explicit={explicit} {given}"
                );
                assert_eq!(
                    work.text(
                        "SELECT value FROM meta WHERE key='task_retry:'||?1",
                        task["task"].as_str().unwrap()
                    ),
                    given["tasks"][0]["task"]
                );
            }
        }
    }
}

#[test]
fn continuing_an_unnamed_writer_cannot_consume_a_siblings_retry() {
    for access in ["files-only", "parent"] {
        continuing_a_writer_beside_a_failed_sibling(access);
    }
}

fn continuing_a_writer_beside_a_failed_sibling(access: &str) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let sibling = asking::asks("opencode", access);
    let writer = asking::asks("opencode", "parent");
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group",
            "assignments":[sibling, writer]}),
    );
    let model = writer["model"].as_str().unwrap();
    fail(&mut work, &given["tasks"][0], model);
    let child = given["tasks"][1]["child"].as_str().unwrap();
    work.opens(child, 1, model);
    work.finishes(child, 1);
    finish_report(&mut work, 1);
    let again = with("opencode", &json!({"continue_child":child}));
    let card = group_card(&mut work, "continue", &[again]);
    let continued = allow_group(&mut work, &card);
    assert_eq!(continued["tasks"][0]["child"], child);
    assert_eq!(continued["tasks"][0]["access"], "parent");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    assert_eq!(standing_limits(&work), i64::from(access == "files-only"));
    assert_eq!(work.pair.count("tasks WHERE replaced_turn=2"), 0);
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
}

#[test]
fn continuing_the_second_of_two_failed_writers_uses_its_own_retry() {
    let writer = asking::asks("opencode", "parent");
    let mut work = failed_group(&[writer.clone(), writer]);
    let child = work.text(
        "SELECT child_thread FROM tasks WHERE instance=?1 AND position=1",
        "opencode",
    );
    let again = with("opencode", &json!({"continue_child":child}));
    let again = replacing(&work, 0, 1, again);
    let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("again", &[again])));
    assert_eq!(given["tasks"][0]["child"], child);
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    assert_eq!(
        work.text(
            "SELECT value FROM meta JOIN tasks ON key='task_retry:'||id WHERE child_thread=?1 AND position=1",
            &child
        ),
        given["tasks"][0]["task"]
    );
}

#[test]
fn a_same_turn_refusal_keeps_the_access_of_the_approved_writers() {
    for has_role in [true, false] {
        for (approvals, siblings) in [(1, false), (2, false), (1, true), (2, true)] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
            let mut work = failed_group(&[reader]);
            let mut first = None;
            for n in 0..approvals {
                let mut choices = vec![if n == 0 {
                    replacing(&work, 0, 0, writer.clone())
                } else {
                    writer.clone()
                }];
                if siblings {
                    choices.push(writer.clone());
                } else if !has_role {
                    choices.push(asking::assign("fake"));
                }
                let card = group_card(&mut work, &format!("write{n}"), &choices);
                let given = allow_group(&mut work, &card);
                if n == 0 {
                    asking::ask_before(&mut work.pair);
                }
                let replacement = first.get_or_insert_with(|| given["tasks"][0]["task"].as_str().unwrap().to_owned());
                assert_eq!(
                    work.text(
                        "SELECT CAST(count(*) AS TEXT) FROM meta m JOIN tasks t ON m.key='task_replaced_by:'||t.id
                         WHERE t.limited_to='files-only' AND m.value=?1",
                        replacement,
                    ),
                    "1",
                    "role={has_role} approvals={approvals} siblings={siblings}"
                );
                for (index, choice) in choices.iter().enumerate() {
                    let task = &given["tasks"][index];
                    let model = choice["model"].as_str().unwrap();
                    if index == 0 || siblings {
                        assert_eq!(task["access"], "parent", "{given}");
                    }
                    if index == usize::from(siblings) {
                        fail(&mut work, task, model);
                    } else {
                        let child = task["child"].as_str().unwrap();
                        work.opens(child, 1, model);
                        work.finishes(child, 1);
                    }
                }
            }
            let missing = missing_reviewer_for_test(has_role);
            let card = group_card(&mut work, "partial", &[asking::assign("fake"), missing]);
            let given = allow_group(&mut work, &card);
            assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
            let child = given["tasks"][0]["child"].as_str().unwrap();
            work.opens(child, 1, MODEL);
            work.finishes(child, 1);
            let saved = work
                .pair
                .count("meta WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit'");
            finish_report(&mut work, 2);
            let default = as_reviewer(asking::assign("opencode"), has_role);
            let card = group_card(&mut work, "default", &[default]);
            let given = allow_group(&mut work, &card);
            assert_eq!(
                (saved, &given["tasks"][0]["access"]),
                (0, &json!("parent")),
                "role={has_role} approvals={approvals} siblings={siblings}"
            );
        }
    }
}

#[test]
fn a_retired_refusal_cannot_limit_the_next_report_while_its_teammate_still_works() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut work = failed_group(&[reader]);
        let missing = replacing(&work, 0, 0, missing_reviewer_for_test(has_role));
        let card = group_card(&mut work, "partial", &[asking::assign("fake"), missing]);
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
        let teammate = given["tasks"][0]["child"].as_str().unwrap();
        work.opens(teammate, 1, MODEL);
        assert_eq!(
            work.pair.count(
                "meta WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit' AND value->>'$.kept' IS NOT NULL"
            ),
            1
        );
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let writer = replacing(&work, 0, 0, writer);
        approve_reporting_group(&mut work, "replace", &[writer]);
        assert_eq!(
            work.pair.count(
                "tasks t JOIN meta m ON m.key='message_member:'||t.id
                 WHERE m.value->>'$.claim'='limit' AND t.replaced_turn=2"
            ),
            1
        );
        finish_report(&mut work, 2);
        asking::ask_before(&mut work.pair);
        let default = as_reviewer(asking::assign("opencode"), has_role);
        let card = group_card(&mut work, "default", &[default]);
        let given = allow_group(&mut work, &card);
        assert_eq!(given["tasks"][0]["access"], "parent", "role={has_role} {given}");
    }
}

#[test]
fn a_permission_downgrade_during_folder_checks_admits_neither_a_retry_nor_its_replacement_sibling() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    for order in [[0, 1], [1, 0]] {
        let mut work = failed_group(&[reader.clone(), reader.clone()]);
        let assignments = [
            replacing(&work, 0, 0, reader.clone()),
            replacing(&work, 0, 1, named(asking::asks("opencode", "parent"), "reviewer")),
        ];
        let card = group_card(&mut work, "retry-and-replace", &order.map(|i| assignments[i].clone()));
        let release = overlaps::hold_approval(&mut work.pair, TOOL, &card);
        asking::parent_reports(&mut work, HarnessKind::OpenCode, "ask-first");
        release(&mut work.pair.service);
        nothing_admitted(&mut work, 2);
        assert_eq!(standing_limits(&work), 2);
        assert_eq!(work.pair.count("task_groups"), 1);
    }
}

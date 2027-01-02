use super::*;

fn reviewer(access: &str) -> Value {
    with("opencode", &json!({"role":"reviewer","access":access}))
}

fn twins() -> Working {
    failed_group(&[reviewer("files-only"), reviewer("files-only")])
}

fn call(work: &mut Working, key: &str, assignments: &[Value]) -> Value {
    let request = tool(&work.pair, "main", "delegate", asking::request(key, assignments));
    work.pair.response(&request)
}

fn reject_group(work: &mut Working, key: &str, assignments: &[Value]) {
    let recorded = |pair: &Pair| {
        [
            pair.count("task_groups"),
            asking::tasks(pair),
            pair.count("meta WHERE key GLOB 'task_retry:*'"),
            pair.count("tasks WHERE replaced_turn IS NOT NULL"),
        ]
    };
    let before = recorded(&work.pair);
    let reply = call(work, key, assignments);
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(recorded(&work.pair), before, "{reply}");
}

fn check_retry(work: &Working, assignment: &Value, task: &Value) {
    let source = assignment["replaces_task"].as_str().unwrap();
    let successor = work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", source);
    assert_eq!(task["task"], successor, "{task}");
    assert_eq!(task["access"], "files-only", "{task}");
    assert!(task["child"].is_string(), "{task}");
}

#[test]
fn identical_reviewers_retry_once_each_in_either_order_and_replay_the_same_receipt() {
    for order in [[0, 1], [1, 0]] {
        let mut work = twins();
        let [first, second] = order.map(|i| replacing(&work, 0, i, reviewer("files-only")));
        let one = std::slice::from_ref(&first);
        let two = std::slice::from_ref(&second);
        let given = asking::receipt(&call(&mut work, "one", one));
        check_retry(&work, &first, &given["tasks"][0]);
        assert_eq!(asking::receipt(&call(&mut work, "one", one)), given);
        refused(&call(&mut work, "one", two), "already identifies a different task");
        reject_group(&mut work, "consumed", one);
        let other = asking::receipt(&call(&mut work, "two", two));
        check_retry(&work, &second, &other["tasks"][0]);
        reject_group(&mut work, "used", two);
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
        assert_eq!(asking::tasks(&work.pair), 4);
    }
}

#[test]
fn an_approved_new_assignment_does_not_consume_a_matching_retry() {
    let mut work = failed_group(&[reviewer("files-only")]);
    let card = group_card(&mut work, "new", &[reviewer("files-only")]);
    let fresh = allow_group(&mut work, &card);
    assert_eq!(fresh["tasks"][0]["access"], "files-only", "{fresh}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
    let retry = replacing(&work, 0, 0, reviewer("files-only"));
    let given = asking::receipt(&call(&mut work, "retry", std::slice::from_ref(&retry)));
    check_retry(&work, &retry, &given["tasks"][0]);
}

#[test]
fn two_reversed_retries_keep_their_own_receipts_beside_a_new_reviewer() {
    let mut work = twins();
    let assignments = [
        replacing(&work, 0, 1, reviewer("files-only")),
        reviewer("files-only"),
        replacing(&work, 0, 0, reviewer("files-only")),
    ];
    let card = group_card(&mut work, "mixed", &assignments);
    let detail = card["detail"].as_str().unwrap();
    let first = detail.find("For assignment 2 on turn 1").unwrap();
    let new = detail.find("New work").unwrap();
    let last = detail.find("For assignment 1 on turn 1").unwrap();
    assert!(first < new && new < last, "{detail}");
    let given = allow_group(&mut work, &card);
    for index in [0, 2] {
        check_retry(&work, &assignments[index], &given["tasks"][index]);
    }
    assert!(given["tasks"][1]["child"].is_string(), "{given}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
}

#[test]
fn an_ended_choice_explains_how_to_give_new_work() {
    let writer = asking::asks("opencode", "parent");
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let parent = work.parent.clone();
    let first = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":parent,"turn":1,"key":"first","assignments":[writer]}),
    );
    fail(&mut work, &first["tasks"][0], writer["model"].as_str().unwrap());
    work.finishes(&parent, 1);
    let report = work.prompt_in(&parent, 2).unwrap();
    work.finishes(&parent, 2);
    by_person(
        &mut work.pair,
        &json!({"op":"send","thread":parent,"text":"Try that again."}),
    );
    work.prompt_in(&parent, 3).unwrap();
    refresh_parent(&mut work.pair);
    let expired = replacing(&work, 0, 0, writer.clone());
    refused(&call(&mut work, "later", &[expired]), "omit replaces_task");
    assert!(report.contains("omit replaces_task"), "{report}");
    let fresh = asking::receipt(&call(&mut work, "fresh", &[writer]));
    assert!(fresh["tasks"][0]["child"].is_string(), "{fresh}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
}

#[test]
fn a_duplicate_or_foreign_source_refuses_the_whole_group() {
    let mut work = twins();
    let local = replacing(&work, 0, 0, reviewer("files-only"));
    reject_group(&mut work, "duplicate", &[local.clone(), local.clone()]);
    let mut foreign = reviewer("files-only");
    let request = json!({
        "op":"delegate","thread":work.pair.target,"turn":1,"key":"elsewhere","assignments":[foreign]
    });
    let given = by_person(&mut work.pair, &request);
    assert_eq!(given["reply"], "delegated", "{given}");
    let task = &given["tasks"][0];
    fail(&mut work, task, foreign["model"].as_str().unwrap());
    foreign["replaces_task"] = task["task"].clone();
    reject_group(&mut work, "foreign", &[local.clone(), foreign]);
    let given = asking::receipt(&call(&mut work, "local", std::slice::from_ref(&local)));
    check_retry(&work, &local, &given["tasks"][0]);
}

#[test]
fn a_replaced_task_cannot_be_retried_in_place_of_its_still_available_twin() {
    let mut work = twins();
    let writer = replacing(&work, 0, 1, reviewer("parent"));
    let card = group_card(&mut work, "replace", &[writer]);
    let given = allow_group(&mut work, &card);
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    let [available, stale] = [0, 1].map(|i| replacing(&work, 0, i, reviewer("files-only")));
    assert_eq!(
        work.text(
            "SELECT value FROM meta WHERE key='task_replaced_by:'||?1",
            stale["replaces_task"].as_str().unwrap()
        ),
        given["tasks"][0]["task"]
    );
    reject_group(&mut work, "stale", &[available.clone(), stale]);
    let retry = asking::receipt(&call(&mut work, "available", std::slice::from_ref(&available)));
    check_retry(&work, &available, &retry["tasks"][0]);
}

#[test]
fn simultaneous_approvals_for_one_retry_cannot_take_its_twins_retry() {
    let mut work = twins();
    asking::ask_before(&mut work.pair);
    let retry = replacing(&work, 0, 1, reviewer("files-only"));
    let first = group_card(&mut work, "first-card", std::slice::from_ref(&retry));
    let pair = &mut work.pair;
    let arguments = asking::request("second-card", std::slice::from_ref(&retry));
    let call = tool(pair, "main", "delegate", arguments);
    let outcome = pair
        .service
        .handle_request_from(TOOL + 1, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    let second = pair.wait_for_request_card();
    for card in [first, second] {
        assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    }
    let replies = catalog::project_replies(&mut pair.service, &mut pair.log, 2);
    let [one, two] = [&replies[0].message, &replies[1].message];
    let (allowed, denied) = if one["ok"] == true { (one, two) } else { (two, one) };
    assert_eq!(denied["ok"], false, "{denied}");
    check_retry(&work, &retry, &asking::receipt(allowed)["tasks"][0]);
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
    assert_eq!(asking::tasks(&work.pair), 3);
}

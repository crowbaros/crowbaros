use super::*;

mod sources;
mod teammates;

fn fail(work: &mut Working, task: &Value, model: &str) {
    let child = task["child"].as_str().unwrap();
    open_on(
        work,
        child,
        &format!("session-{child}"),
        task["mode"].as_str().unwrap(),
        model,
    );
    if task.get("system_copy").is_none() {
        work.prompt_in(child, 1).unwrap();
        work.pair.selected(HarnessEvent::PromptFinished {
            thread_id: child.into(),
            turn: 1,
            outcome: TurnOutcome::Failed("No result".into()),
        });
    }
    until(work, "the assignment to fail", |work| work.task_of(child) == "failed");
}

pub(super) fn report_failure(work: &mut Working, task: &Value, model: &str) {
    fail(work, task, model);
    let parent = work.parent.clone();
    work.finishes(&parent, 1);
    work.prompt_in(&parent, 2).unwrap();
}

fn failed_group(assignments: &[Value]) -> Working {
    failed_group_in(assignments, false)
}

fn failed_group_in(assignments: &[Value], project: bool) -> Working {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, project);
    install_copy_tools(&mut work.pair);
    let marker = work.pair._dir.0.join("no-copy");
    std::fs::write(&marker, "").unwrap();
    let parent = work.parent.clone();
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":parent,"turn":1,"key":"first","report":"group","assignments":assignments}),
    );
    let tasks = given["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), assignments.len(), "{given}");
    for (task, assignment) in tasks.iter().zip(assignments) {
        assert!(task["child"].is_string(), "{given}");
        fail(&mut work, task, assignment["model"].as_str().unwrap());
    }
    work.finishes(&parent, 1);
    work.prompt_in(&parent, 2).unwrap();
    refresh_parent(&mut work.pair);
    std::fs::remove_file(marker).unwrap();
    work
}

fn refresh_parent(pair: &mut Pair) {
    pair.harness.take_calls();
    let read = json!({"op":"models","instance":"fake","cwd":pair.project,"refresh":true});
    let requested = pair.service.handle_request(3, true, false, &read, &mut pair.log);
    assert!(requested.reply.is_none(), "{:?}", requested.reply);
    asking::answer_models_asked(pair, MODEL);
}

fn experiment() -> Value {
    with(
        "opencode",
        &json!({"access":"parent","workspace":{"type":"system_copy"}}),
    )
}

#[test]
fn a_read_only_sibling_and_an_experiment_can_retry_separately_on_the_same_target() {
    let choices = [asking::asks("opencode", "files-only"), experiment()];
    let mut work = failed_group(&choices);
    let [reader, copy] = choices;
    let choices = [replacing(&work, 0, 0, reader), replacing(&work, 0, 1, copy)];
    let call = tool(&work.pair, "main", "delegate", asking::request("fresh", &choices[1..]));
    let again = asking::receipt(&work.pair.response(&call));
    assert_eq!(again["tasks"][0]["system_copy"]["state"], "preparing", "{again}");
    let call = tool(&work.pair, "main", "delegate", asking::request("read", &choices[..1]));
    let reader = asking::receipt(&work.pair.response(&call));
    assert_eq!(reader["tasks"][0]["access"], "files-only", "{reader}");
    assert!(reader["tasks"][0].get("system_copy").is_none(), "{reader}");
}

#[test]
fn one_experiment_cannot_lift_a_siblings_read_only_limit_for_a_second_experiment() {
    let mut work = failed_group(&[asking::asks("opencode", "files-only"), experiment()]);
    let request = asking::request("two", &[replacing(&work, 0, 1, experiment()), experiment()]);
    let call = tool(&work.pair, "main", "delegate", request);
    let card = asked(&mut work.pair, &call);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("In a system copy"), "{detail}");
    assert!(detail.contains("Won’t start: A system experiment needs"), "{detail}");
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    assert_eq!(given["tasks"][0]["system_copy"]["state"], "preparing", "{given}");
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
}

#[test]
fn an_unshown_experiment_cannot_replace_the_persons_ordinary_choice() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    choose(&work.pair, &experiment()["model"], "parent");
    let request = partial(experiment());
    let call = tool(&work.pair, "main", "delegate", request);
    let card = asked(&mut work.pair, &call);
    assert!(card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    assert!(
        given["tasks"][1]["refusal"]
            .as_str()
            .unwrap()
            .contains("waits for assignment 1"),
        "{given}"
    );
    report_failure(&mut work, &given["tasks"][2], MODEL);
    let changed = replacing(&work, 0, 1, experiment());
    let card = replacement(&mut work, changed);
    let requested = card["detail"].as_str().unwrap().lines().next().unwrap();
    assert!(
        requested.starts_with("Requested:") && !requested.contains("System copy"),
        "{card}"
    );
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let original = replacing(&work, 0, 1, asking::assign("opencode"));
    let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("ordinary", &[original])));
    assert_eq!(again["tasks"][0]["access"], "parent", "{again}");
    assert!(again["tasks"][0].get("system_copy").is_none(), "{again}");
}

fn partial(mut dependent: Value) -> Value {
    let unplaced = with("fake", &json!({"workspace":{"type":"copy"}}));
    dependent["after"] = json!([1]);
    asking::request("partial", &[unplaced, dependent, asking::assign("fake")])
}

fn approve_partial_and_report(work: &mut Working, requested: &Value, sibling: &Value, turn: u64) {
    let before = asking::tasks(&work.pair);
    let mut request = partial(requested.clone());
    request["assignments"][2] = sibling.clone();
    request["report"] = json!("group");
    let card = asking::card(&mut work.pair, request);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("Requested:") && detail.contains("waits for assignment 1"),
        "{detail}"
    );
    assert_eq!(asking::tasks(&work.pair), before);
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
    assert!(
        given["tasks"][1]["refusal"]
            .as_str()
            .unwrap()
            .contains("waits for assignment 1"),
        "{given}"
    );
    let child = given["tasks"][2]["child"].as_str().unwrap();
    work.opens(child, 1, sibling["model"].as_str().unwrap());
    work.finishes(child, 1);
    let parent = work.parent.clone();
    work.finishes(&parent, turn);
    work.prompt_in(&parent, turn + 1).unwrap();
    assert_eq!(asking::tasks(&work.pair), before + 3);
}

#[test]
fn a_dependency_refusal_cannot_switch_placement_on_a_group_retry() {
    let ordinary = asking::asks("opencode", "parent");
    for (chosen, requested, sibling) in [
        (ordinary.clone(), experiment(), asking::assign("fake")),
        (experiment(), ordinary.clone(), asking::assign("fake")),
        (experiment(), ordinary, asking::asks("opencode", "files-only")),
    ] {
        let mut work = failed_group(&[asking::assign("fake"), chosen.clone(), sibling.clone()]);
        assert_eq!(asking::tasks(&work.pair), 3);
        let requested = replacing(&work, 0, 1, requested);
        let sibling = replacing(&work, 0, 2, sibling);
        approve_partial_and_report(&mut work, &requested, &sibling, 2);
        let card = asking::card(&mut work.pair, asking::request("another", &[requested]));
        let detail = card["detail"].as_str().unwrap();
        assert!(detail.starts_with("Requested:"), "{detail}");
        assert_eq!(
            detail.lines().next().unwrap().contains(" · System copy"),
            chosen["workspace"].is_object(),
            "{detail}"
        );
        assert_eq!(asking::tasks(&work.pair), 6);
        assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
        refused(&work.pair.next(), "declined");
        let chosen = replacing(&work, 0, 1, chosen);
        let again = asking::receipt(&asking::reply(
            &mut work.pair,
            asking::request("same", std::slice::from_ref(&chosen)),
        ));
        assert_eq!(
            again["tasks"][0]["system_copy"].is_object(),
            chosen["workspace"].is_object(),
            "{again}"
        );
    }
}

#[test]
fn approving_a_sibling_does_not_raise_the_refused_members_files_only_limit() {
    let reader = asking::asks("opencode", "files-only");
    for turn in [2, 1] {
        let mut work = if turn == 2 {
            failed_group(std::slice::from_ref(&reader))
        } else {
            let work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
            choose(&work.pair, &reader["model"], "files-only");
            work
        };
        let mut writable = asking::asks("opencode", "parent");
        if turn == 2 {
            writable = replacing(&work, 0, 0, writable);
        }
        approve_partial_and_report(&mut work, &writable, &asking::assign("fake"), turn);
        let before = asking::tasks(&work.pair);
        refresh_parent(&mut work.pair);
        let extra = asking::request("extra", &[asking::assign("fake")]);
        let card = asking::card(&mut work.pair, extra);
        assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
        assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
        refused(&work.pair.next(), "declined");
        let card = asking::card(&mut work.pair, asking::request("another", &[writable]));
        assert!(
            card["detail"]
                .as_str()
                .unwrap()
                .contains("more than you chose for it: Files only"),
            "{card}"
        );
        assert_eq!(asking::tasks(&work.pair), before);
        assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
        refused(&work.pair.next(), "declined");
        let held = replacing(&work, 0, usize::from(turn == 1), reader.clone());
        let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("same", &[held])));
        assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
    }
}

#[test]
fn an_unavailable_project_copy_does_not_raise_a_chosen_read_limit() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let writable = with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}}));
    choose(&work.pair, &writable["model"], "files-only");
    let request = asking::request("partial", &[writable.clone(), writable, asking::assign("fake")]);
    let card = asking::card(&mut work.pair, request);
    assert!(
        card["detail"].as_str().unwrap().contains("folder is in no project"),
        "{card}"
    );
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    let id = given["tasks"][0]["task"].as_str().unwrap();
    assert_eq!(
        work.text(
            "SELECT limited_to FROM tasks WHERE id=?1 AND person_chose AND state='refused'",
            id
        ),
        "files-only"
    );
    assert_eq!(
        work.text(
            "SELECT CAST(count(*) AS TEXT) FROM tasks WHERE group_id=?1 AND person_chose AND state='refused'",
            given["group"].as_str().unwrap()
        ),
        "1"
    );
}

#[test]
fn a_matching_partial_retry_keeps_the_chosen_experiment_after_a_dependency_refusal() {
    let mut work = failed_group(&[asking::assign("fake"), experiment(), asking::assign("fake")]);
    let mut request = partial(replacing(&work, 0, 1, experiment()));
    request["assignments"][0] = replacing(&work, 0, 0, request["assignments"][0].clone());
    request["assignments"][2] = replacing(&work, 0, 2, asking::assign("fake"));
    let given = asking::receipt(&asking::reply(&mut work.pair, request));
    assert!(
        given["tasks"][1]["refusal"]
            .as_str()
            .unwrap()
            .contains("waits for assignment 1"),
        "{given}"
    );
    assert!(given["tasks"][2]["child"].is_string(), "{given}");
    let moved = replacing(&work, 0, 1, asking::assign("opencode"));
    let card = replacement(&mut work, moved);
    assert!(card["detail"].as_str().unwrap().contains(" · System copy"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let copy = replacing(&work, 0, 1, experiment());
    let retry = asking::receipt(&asking::reply(&mut work.pair, asking::request("fresh", &[copy])));
    assert_eq!(retry["tasks"][0]["system_copy"]["state"], "preparing", "{retry}");
}

fn sibling_card(work: &mut Working, key: &str, peer: u64) -> (u64, Value) {
    let mut request = asking::request(key, &[experiment(), asking::assign("fake")]);
    request["report"] = json!("group");
    let pair = &mut work.pair;
    let call = tool(pair, "main", "delegate", request);
    let outcome = pair
        .service
        .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    let card = outcome
        .broadcasts
        .into_iter()
        .find(|event| event.message["event"] == "request")
        .unwrap()
        .message;
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("Requested:") && detail.contains("Won’t start") && detail.contains("permission to edit"),
        "{detail}"
    );
    (peer, card)
}

fn approve_sibling(work: &mut Working, (peer, card): (u64, Value)) {
    let pair = &mut work.pair;
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, peer));
    assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
    let child = given["tasks"][1]["child"].as_str().unwrap();
    work.opens(child, 1, MODEL);
    work.finishes(child, 1);
}

fn report_siblings(work: &mut Working) {
    let parent = work.parent.clone();
    work.finishes(&parent, 1);
    work.prompt_in(&parent, 2).unwrap();
}

fn choose_members(work: &Working, roles: &[&str], access: &str) {
    let target = json!({"instance":"opencode","model":experiment()["model"],"effort":"high"});
    let members = roles
        .iter()
        .map(|role| {
            let mut member = json!({"role":role,"target":target,"access":access});
            if access == "parent" {
                member["mode"] = json!(FULL);
            }
            member
        })
        .collect::<Vec<_>>();
    let mut selected = target;
    selected["access"] = json!(access);
    selected["saved"] = json!({"members":members});
    if roles.len() > 1 {
        selected["saved"]["team"] = json!("second-look");
    }
    work.pair
        .db
        .execute(
            "UPDATE turns SET delegate=?1 WHERE thread_id=?2 AND turn_number=1",
            (selected.to_string(), &work.parent),
        )
        .unwrap();
}

#[test]
fn a_roleless_refusal_keeps_a_saved_reviewers_limit_on_the_next_turn() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    choose_members(&work, &["reviewer"], "files-only");
    let partial = sibling_card(&mut work, "partial", TOOL);
    approve_sibling(&mut work, partial);
    report_siblings(&mut work);
    let writable = asking::asks("opencode", "parent");
    let card = asking::card(&mut work.pair, asking::request("write", &[writable]));
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.starts_with("Requested: Role reviewer"), "{detail}");
    assert!(detail.contains("more than you chose for it: Files only"), "{detail}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let mut read = asking::asks("opencode", "files-only");
    let plain = replacing(&work, 0, 0, read.clone());
    let card = asking::card(&mut work.pair, asking::request("plain", &[plain]));
    assert!(
        card["detail"].as_str().unwrap().starts_with("Requested: Role reviewer"),
        "{card}"
    );
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    read["role"] = json!("reviewer");
    let retry = replacing(&work, 0, 0, read.clone());
    let call = tool(&work.pair, "main", "delegate", asking::request("same", &[retry]));
    let again = asking::receipt(&work.pair.response(&call));
    assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
    let card = replacement(&mut work, read);
    assert!(
        card["detail"].as_str().unwrap().starts_with("Requested: Role reviewer"),
        "{card}"
    );
    assert_eq!(asking::tasks(&work.pair), 3);
}

#[test]
fn two_partial_groups_cannot_multiply_a_single_chosen_retry() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    choose(&work.pair, &experiment()["model"], "files-only");
    let first = sibling_card(&mut work, "first", TOOL);
    let second = sibling_card(&mut work, "second", TOOL + 1);
    approve_sibling(&mut work, second);
    refresh_parent(&mut work.pair);
    approve_sibling(&mut work, first);
    report_siblings(&mut work);
    let read = asking::asks("opencode", "files-only");
    let duplicate = replacing(&work, 1, 0, read.clone());
    let denied = asking::reply(&mut work.pair, asking::request("duplicate", &[duplicate]));
    assert_eq!(denied["ok"], false, "{denied}");
    let retry = replacing(&work, 0, 0, read.clone());
    let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("one", &[retry])));
    assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
    let card = asking::card(&mut work.pair, asking::request("two", &[read]));
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), 5);
}

fn replace_experiment(work: &mut Working) -> Value {
    let ordinary = asking::asks("opencode", "parent");
    let mut request = partial(ordinary.clone());
    request["assignments"][2] = replacing(work, 0, 0, ordinary);
    let card = asking::card(&mut work.pair, request);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.lines().next().unwrap().contains(" · System copy"), "{detail}");
    assert!(detail.contains("waits for assignment 1"), "{detail}");
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let started = &given["tasks"][2];
    assert!(
        started["child"].is_string() && started.get("system_copy").is_none(),
        "{given}"
    );
    started.clone()
}

#[test]
fn a_refused_duplicate_cannot_keep_the_experiment_the_person_replaced() {
    for after_report in [false, true] {
        let mut work = failed_group(&[experiment()]);
        let started = replace_experiment(&mut work);
        if after_report {
            let ordinary = asking::asks("opencode", "parent");
            fail(&mut work, &started, ordinary["model"].as_str().unwrap());
            let parent = work.parent.clone();
            work.finishes(&parent, 2);
            work.prompt_in(&parent, 3).unwrap();
            let ordinary = replacing(&work, 1, 2, ordinary);
            let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("retry", &[ordinary])));
            assert!(again["tasks"][0].get("system_copy").is_none(), "{again}");
        }
        let card = asking::card(&mut work.pair, asking::request("extra", &[experiment()]));
        assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
        assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
        refused(&work.pair.next(), "declined");
        assert_eq!(asking::tasks(&work.pair), 4 + i64::from(after_report));
    }
}

#[test]
fn one_refused_assignment_keeps_only_one_of_two_earlier_choices() {
    let ordinary = asking::asks("opencode", "parent");
    let mut work = failed_group(&[ordinary.clone(), ordinary.clone()]);
    let held = replacing(&work, 0, 0, ordinary.clone());
    let mut request = partial(held.clone());
    request["assignments"][2] = replacing(&work, 0, 1, asking::assign("fake"));
    let card = asking::card(&mut work.pair, request);
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let replaced = replacing(&work, 0, 1, ordinary.clone());
    let denied = asking::reply(&mut work.pair, asking::request("replaced", &[replaced]));
    assert_eq!(denied["ok"], false, "{denied}");
    let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("one", &[held])));
    assert!(again["tasks"][0]["child"].is_string(), "{again}");
    let card = asking::card(&mut work.pair, asking::request("two", &[ordinary]));
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), 6);
}

#[test]
fn allowing_the_requested_member_after_a_partial_refusal_leaves_one_retry() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    choose(&work.pair, &experiment()["model"], "files-only");
    let partial = sibling_card(&mut work, "partial", TOOL);
    approve_sibling(&mut work, partial);
    let read = asking::asks("opencode", "files-only");
    let card = asking::card(&mut work.pair, asking::request("read", std::slice::from_ref(&read)));
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    fail(&mut work, &given["tasks"][0], read["model"].as_str().unwrap());
    report_siblings(&mut work);
    let retry = replacing(&work, 1, 0, read.clone());
    let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("one", &[retry])));
    assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
    let card = asking::card(&mut work.pair, asking::request("two", &[read]));
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(asking::tasks(&work.pair), 4);
}

#[test]
fn a_refused_experiment_cannot_add_a_role() {
    refused_reviewer(false);
}

#[test]
fn a_refused_edit_cannot_enable_messages_for_a_saved_reviewer() {
    refused_reviewer(true);
}

fn refused_reviewer(add_messages: bool) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    if add_messages {
        choose_members(&work, &["reviewer"], "files-only");
    } else {
        choose(&work.pair, &experiment()["model"], "files-only");
    }
    let mut trial = if add_messages {
        with("opencode", &json!({"files":["src/main.rs"]}))
    } else {
        experiment()
    };
    trial["role"] = json!("reviewer");
    let mut request = asking::request("partial", &[trial, asking::assign("fake")]);
    request["messages"] = json!(add_messages);
    request["report"] = json!("group");
    let call = tool(&work.pair, "main", "delegate", request);
    let card = work.pair.request(&call);
    assert!(card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
    approve_sibling(&mut work, (TOOL, card));
    report_siblings(&mut work);

    let mut reviewer = asking::asks("opencode", "files-only");
    reviewer["role"] = json!("reviewer");
    let mut changed = asking::request("changed", &[replacing(&work, 0, 0, reviewer.clone())]);
    changed["messages"] = json!(add_messages);
    let call = tool(&work.pair, "main", "delegate", changed);
    let card = work.pair.request(&call);
    let label = card["detail"].as_str().unwrap().lines().next().unwrap();
    assert!(label.starts_with("Requested:"), "{card}");
    assert_eq!(label.contains("reviewer"), add_messages, "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let chosen = if add_messages {
        reviewer
    } else {
        asking::asks("opencode", "files-only")
    };
    let chosen = replacing(&work, 0, 0, chosen);
    let call = tool(&work.pair, "main", "delegate", asking::request("same", &[chosen]));
    let again = asking::receipt(&work.pair.response(&call));
    assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
    assert_eq!(asking::tasks(&work.pair), 3);
}

#[test]
fn a_refused_duplicate_cannot_keep_the_folder_after_an_experiment_succeeds() {
    let ordinary = asking::asks("opencode", "parent");
    let mut work = failed_group(&[asking::assign("fake"), ordinary.clone()]);
    let mut request = partial(ordinary.clone());
    request["assignments"][2] = replacing(&work, 0, 1, experiment());
    request["report"] = json!("group");
    let card = asking::card(&mut work.pair, request);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.contains("waits for assignment 1") && detail.contains("In a system copy"),
        "{detail}"
    );
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let child = given["tasks"][2]["child"].as_str().unwrap();
    open_on(
        &mut work,
        child,
        "experiment",
        READS,
        ordinary["model"].as_str().unwrap(),
    );
    until(&mut work, "the experiment to start", |work| {
        work.text("SELECT system_copy->>'$.state' FROM tasks WHERE child_thread=?1", child) == "ready"
    });
    work.finishes(child, 1);
    let parent = work.parent.clone();
    work.finishes(&parent, 2);
    work.prompt_in(&parent, 3).unwrap();
    let card = asking::card(&mut work.pair, asking::request("extra", &[ordinary]));
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
    assert_eq!(asking::tasks(&work.pair), 5);
}

fn group_card(work: &mut Working, key: &str, assignments: &[Value]) -> Value {
    let mut request = asking::request(key, assignments);
    request["report"] = json!("group");
    if assignments.iter().any(|choice| choice["role"].is_string()) {
        let call = tool(&work.pair, "main", "delegate", request);
        work.pair.request(&call)
    } else {
        asking::card(&mut work.pair, request)
    }
}

fn allow_group(work: &mut Working, card: &Value) -> Value {
    assert_eq!(work.pair.answer(card, "once")["reply"], "ok");
    asking::receipt(&work.pair.next())
}

fn approve_choices(work: &mut Working, key: &str, assignments: &[Value], refused: Option<usize>) {
    let card = group_card(work, key, assignments);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.starts_with("Requested:"), "{card}");
    assert_eq!(detail.contains("Won’t start"), refused.is_some(), "{card}");
    let given = allow_group(work, &card);
    for (index, assignment) in assignments.iter().enumerate() {
        let task = &given["tasks"][index];
        if Some(index) == refused {
            assert!(task["refusal"].is_string(), "{given}");
        } else {
            let child = task["child"].as_str().unwrap();
            work.opens(child, 1, assignment["model"].as_str().unwrap());
            work.finishes(child, 1);
        }
    }
}

fn send_team(work: &mut Working, reviewer_access: &str) {
    let parent = work.parent.clone();
    let target = json!({"instance":"opencode","model":experiment()["model"],"effort":"high"});
    let mut reviewer = json!({"role":"reviewer","target":target,"access":reviewer_access});
    if reviewer_access == "parent" {
        reviewer["mode"] = json!(FULL);
    }
    let pick = json!({"kind":"saved","choice":{"team":"second-look","members":[
        {"role":"researcher","target":target,"access":"files-only"},
        reviewer
    ]}});
    let send = json!({"op":"send","thread":parent,"text":"Check the work.","delegate":pick});
    let pair = &mut work.pair;
    let given = pair
        .service
        .handle_request(PERSON, true, false, &send, &mut pair.log)
        .reply
        .unwrap_or_else(|| {
            catalog::project_replies(&mut pair.service, &mut pair.log, 1)
                .remove(0)
                .message
        });
    assert_eq!(given["reply"], "queued", "{given}");
    work.finishes(&parent, 1);
    work.prompt_in(&parent, 2).unwrap();
}

fn check_remaining_member(
    work: &mut Working,
    source: &str,
    role: &str,
    access: &str,
    (group, position): (usize, usize),
) {
    let write = asking::asks("opencode", "parent");
    let card = asking::card(&mut work.pair, asking::request("write", &[write]));
    let detail = card["detail"].as_str().unwrap();
    assert_eq!(
        detail.contains("more than you chose for it: Files only"),
        access == "files-only",
        "{card}"
    );
    assert!(detail.starts_with(&format!("Requested: {source} {role}")), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let retry = with("opencode", &json!({"role":role,"access":access}));
    let member = replacing(work, group, position, retry.clone());
    let call = tool(&work.pair, "main", "delegate", asking::request("one", &[member]));
    let again = asking::receipt(&work.pair.response(&call));
    assert_eq!(again["tasks"][0]["access"], access, "{again}");
    let card = replacement(work, retry);
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
}

fn check_teammates(refused: &str, named_start: bool, separate: Option<bool>, reviewer_access: &str) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    install_copy_tools(&mut work.pair);
    send_team(&mut work, reviewer_access);
    refresh_parent(&mut work.pair);
    let mut reader = asking::asks("opencode", "files-only");
    let mut trial = experiment();
    if named_start {
        reader["role"] = json!(if refused == "researcher" {
            "reviewer"
        } else {
            "researcher"
        });
    } else {
        trial["role"] = json!(refused);
    }
    if let Some(trial_first) = separate {
        let read = [reader];
        let group = [trial, asking::assign("fake")];
        let mut requests = [(&read[..], None), (&group[..], Some(0))];
        if trial_first {
            requests.reverse();
        }
        approve_choices(&mut work, "first", requests[0].0, requests[0].1);
        refresh_parent(&mut work.pair);
        approve_choices(&mut work, "second", requests[1].0, requests[1].1);
    } else {
        approve_choices(&mut work, "partial", &[reader, trial], Some(1));
    }
    let parent = work.parent.clone();
    work.finishes(&parent, 2);
    work.prompt_in(&parent, 3).unwrap();
    let access = if refused == "reviewer" {
        reviewer_access
    } else {
        "files-only"
    };
    let member = separate.map_or((0, 1), |trial_first| (usize::from(!trial_first), 0));
    check_remaining_member(&mut work, "Team second-look ·", refused, access, member);
}

#[test]
fn an_unnamed_reader_leaves_the_named_experimenters_choice_available() {
    for role in ["researcher", "reviewer"] {
        check_teammates(role, false, None, "files-only");
    }
}

#[test]
fn a_refused_experiment_keeps_the_unused_teammate_on_the_same_target() {
    for role in ["reviewer", "researcher"] {
        check_teammates(role, true, None, "files-only");
    }
}

#[test]
fn a_refused_experiment_skips_the_teammate_used_in_another_group() {
    for trial_first in [false, true] {
        check_teammates("reviewer", true, Some(trial_first), "files-only");
        check_teammates("researcher", false, Some(trial_first), "files-only");
    }
}

#[test]
fn a_refused_experiment_keeps_the_right_access_when_teammates_have_different_limits() {
    for order in [None, Some(false), Some(true)] {
        check_teammates("researcher", false, order, "parent");
        check_teammates("reviewer", true, order, "parent");
    }
}

fn lower_refusal(saved: bool) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let mut chosen = asking::asks("opencode", "parent");
    if saved {
        choose_members(&work, &["reviewer"], "parent");
        chosen["role"] = json!("reviewer");
    } else {
        choose(&work.pair, &chosen["model"], "parent");
    }
    let read = asking::asks("opencode", "files-only");
    approve_partial_and_report(&mut work, &read, &asking::assign("fake"), 1);
    let asked = work.text(
        "SELECT limited_to FROM tasks WHERE instance=?1 AND state='refused'",
        "opencode",
    );
    assert_eq!(asked, "files-only");
    if saved {
        let different = replacing(
            &work,
            0,
            1,
            with("opencode", &json!({"role":"reviewer","access":"files-only"})),
        );
        let call = tool(
            &work.pair,
            "main",
            "delegate",
            asking::request("different", &[different]),
        );
        let card = work.pair.request(&call);
        assert!(
            card["detail"].as_str().unwrap().starts_with("Requested: Role reviewer"),
            "{card}"
        );
        assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
        refused(&work.pair.next(), "declined");
    }
    let retry = replacing(&work, 0, 1, chosen.clone());
    let changed = asking::request("extra", &[retry.clone(), asking::assign("fake")]);
    let card = if saved {
        let call = tool(&work.pair, "main", "delegate", changed);
        work.pair.request(&call)
    } else {
        asking::card(&mut work.pair, changed)
    };
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("Requested:") && !detail.contains("more than you chose"),
        "{detail}"
    );
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let call = tool(&work.pair, "main", "delegate", asking::request("retry", &[retry]));
    let reply = asking::receipt(&work.pair.response(&call));
    let task = &reply["tasks"][0];
    assert_eq!(task["access"], "parent", "{reply}");
    assert_eq!(task["mode"], FULL, "{reply}");
    let card = replacement(&mut work, chosen);
    assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
}

#[test]
fn a_refused_request_for_less_access_keeps_the_original_choice() {
    lower_refusal(false);
}

#[test]
fn a_refused_request_for_less_access_keeps_the_saved_mode() {
    lower_refusal(true);
}

#[test]
fn a_refused_duplicate_cannot_preserve_the_role_an_approved_reader_replaces() {
    let reader = with("opencode", &json!({"role":"researcher","access":"files-only"}));
    let editor = with("opencode", &json!({"role":"implementer","access":"parent"}));
    let mut work = failed_group(&[reader.clone(), editor.clone()]);
    let mut trial = experiment();
    trial["role"] = json!("researcher");
    let changed = replacing(&work, 0, 1, reader);
    let refused = replacing(&work, 0, 0, trial);
    let card = group_card(&mut work, "partial", &[changed, refused]);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.contains("implementer") && detail.contains("Won’t start"),
        "{card}"
    );
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    fail(&mut work, &given["tasks"][0], editor["model"].as_str().unwrap());
    let parent = work.parent.clone();
    work.finishes(&parent, 2);
    work.prompt_in(&parent, 3).unwrap();
    let card = replacement(&mut work, editor);
    let requested = card["detail"].as_str().unwrap().lines().next().unwrap();
    assert!(
        requested.contains("researcher") && !requested.contains("implementer"),
        "{card}"
    );
    assert_eq!(asking::tasks(&work.pair), 4);
}

#[test]
fn two_unnamed_starts_cannot_leave_an_extra_retry_for_a_refused_teammate() {
    for access in ["files-only", "parent"] {
        let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
        install_copy_tools(&mut work.pair);
        send_team(&mut work, access);
        refresh_parent(&mut work.pair);
        let start = asking::asks("opencode", access);
        let mut trial = if access == "parent" {
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}}))
        } else {
            experiment()
        };
        trial["role"] = json!("reviewer");
        let card = group_card(&mut work, "partial", &[start.clone(), start.clone(), trial]);
        assert!(card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
        let given = allow_group(&mut work, &card);
        let tasks = &given["tasks"];
        assert!(tasks[2]["refusal"].is_string(), "{given}");
        let model = start["model"].as_str().unwrap();
        fail(&mut work, &tasks[0], model);
        let child = tasks[1]["child"].as_str().unwrap();
        open_on(&mut work, child, "second", tasks[1]["mode"].as_str().unwrap(), model);
        work.finishes(child, 1);
        let parent = work.parent.clone();
        work.finishes(&parent, 2);
        work.prompt_in(&parent, 3).unwrap();
        let reviewer = with("opencode", &json!({"role":"reviewer","access":access}));
        let unapproved = replacing(&work, 0, 2, reviewer.clone());
        let denied = asking::reply(&mut work.pair, asking::request("refused", &[unapproved]));
        assert_eq!(denied["ok"], false, "{denied}");
        let card = replacement(&mut work, reviewer);
        assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
        assert_eq!(asking::tasks(&work.pair), 3);
    }
}

#[test]
fn an_unnamed_reader_keeps_the_refused_role_from_an_earlier_turn() {
    let chosen = ["researcher", "reviewer"].map(|role| with("opencode", &json!({"role":role,"access":"files-only"})));
    for (earlier, sibling, requested, held, position) in [
        (
            &chosen[..],
            asking::asks("opencode", "files-only"),
            "researcher",
            "researcher",
            0,
        ),
        (
            &chosen[..],
            asking::asks("opencode", "files-only"),
            "reviewer",
            "reviewer",
            1,
        ),
        (&chosen[1..], asking::assign("fake"), "researcher", "reviewer", 0),
    ] {
        let mut work = failed_group(earlier);
        let mut trial = experiment();
        trial["role"] = json!(requested);
        let trial = replacing(&work, 0, position, trial);
        let sibling = if earlier.len() == 2 {
            replacing(&work, 0, 1 - position, sibling)
        } else {
            sibling
        };
        approve_choices(&mut work, "partial", &[sibling, trial], Some(1));
        let parent = work.parent.clone();
        work.finishes(&parent, 2);
        work.prompt_in(&parent, 3).unwrap();
        check_remaining_member(&mut work, "Role", held, "files-only", (0, position));
    }
}

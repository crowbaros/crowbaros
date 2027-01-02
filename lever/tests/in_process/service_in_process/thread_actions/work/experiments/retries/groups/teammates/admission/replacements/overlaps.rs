use super::*;

mod readers;

#[test]
fn each_reviewer_replaces_only_its_own_predecessor() {
    for role in [Some("reviewer"), Some("researcher"), None] {
        let reader = named(asking::asks("opencode", "files-only"), "reviewer");
        let mut work = failed_group(&[reader.clone(), reader]);
        let writer = asking::asks("opencode", "parent");
        let mut choices = vec![replacing(&work, 0, 1, named(writer.clone(), "reviewer"))];
        if let Some(role) = role {
            choices.push(replacing(&work, 0, 0, named(writer, role)));
        }
        let card = group_card(&mut work, "replace", &choices);
        let given = allow_group(&mut work, &card);
        for (index, choice) in choices.iter().enumerate() {
            let task = &given["tasks"][index];
            assert_eq!(task["access"], "parent", "{given}");
            let replaced = work.text(
                "SELECT coalesce(group_concat(substr(key,length('task_replaced_by:')+1)),'') FROM meta
                 WHERE key GLOB 'task_replaced_by:*' AND value=?1",
                task["task"].as_str().unwrap(),
            );
            assert_eq!(
                replaced,
                if choice["role"] == "reviewer" {
                    choice["replaces_task"].as_str().unwrap()
                } else {
                    ""
                },
                "{given}"
            );
        }
        if role.is_none() {
            assert_eq!(standing_limits(&work), 1);
        }
    }
}

#[test]
fn a_copy_that_cannot_start_keeps_the_reader_and_its_linked_limit() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let copy = as_reviewer(experiment(), has_role);
        let mut work = failed_group_in(&[reader, copy], true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let other = named(asking::asks("opencode", "files-only"), "researcher");
        let mut missing = as_reviewer(asking::assign("opencode"), has_role);
        missing["files"] = json!(["text"]);
        let other = replacing(&work, 0, 1, other);
        let missing = replacing(&work, 0, 0, missing);
        approve_choices(&mut work, "partial", &[other, missing], Some(1));
        finish_report(&mut work, 2);
        let held = "tasks t JOIN meta m ON m.key='message_member:'||t.id
            WHERE m.value->>'$.claim'='limit' AND m.value->>'$.kept' IS NOT NULL AND t.replaced_turn IS NULL";
        assert_eq!(work.pair.count(held), 1);
        let writer = as_reviewer(
            with(
                "opencode",
                &json!({
                    "access":"parent","workspace":{"type":"copy","compare_with":"0".repeat(40)}
                }),
            ),
            has_role,
        );
        let writer = replacing(&work, 0, 0, writer);
        let card = group_card(&mut work, "replace", &[writer, asking::assign("fake")]);
        let given = allow_group(&mut work, &card);
        assert!(
            given["tasks"][0]["refusal"]
                .as_str()
                .unwrap()
                .contains("Commit 0000000"),
            "{given}"
        );
        let child = given["tasks"][1]["child"].as_str().unwrap();
        work.opens(child, 1, MODEL);
        work.finishes(child, 1);
        finish_report(&mut work, 3);
        assert_eq!((standing_limits(&work), work.pair.count(held)), (1, 1));
        assert_eq!(
            work.text(
                "SELECT CAST(person_chose AS TEXT) FROM tasks WHERE id=?1",
                given["tasks"][0]["task"].as_str().unwrap()
            ),
            "0"
        );
        let choice = replacing(&work, 0, 0, as_reviewer(asking::assign("opencode"), has_role));
        let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("default", &[choice])));
        assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
    }
}

pub(super) fn teammate_card(pair: &mut Pair, assignments: &[Value]) -> Value {
    let mut request = asking::request("partial", assignments);
    request["report"] = json!("group");
    let call = tool(pair, "main", "delegate", request);
    let outcome = pair
        .service
        .handle_request_from(TOOL + 1, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    pair.wait_for_request_card()
}

pub(super) fn hold_approval(pair: &mut Pair, peer: u64, card: &Value) -> impl FnOnce(&mut Service) + use<> {
    assert_eq!(pair.answer(card, "once")["reply"], "ok");
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(release) = pair.service.hold_assignment_for_test(peer, false) {
            break release;
        }
        assert!(Instant::now() < deadline, "waiting for the folder check");
        let wake = pair.service.on_wake(&mut pair.log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
    }
}

#[test]
fn approving_a_teammate_cannot_erase_a_refused_readers_limit_in_either_order() {
    for has_role in [true, false] {
        for (overlap, teammate_first) in [(false, true), (true, true), (true, false)] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group(&[reader]);
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            let missing = as_reviewer(
                with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
                has_role,
            );
            let missing = replacing(&work, 0, 0, missing);
            let first = group_card(&mut work, "teammate", &[other.clone(), asking::assign("fake")]);
            let pair = &mut work.pair;
            let partial = [other.clone(), missing];
            let second = overlap.then(|| teammate_card(pair, &partial));
            let answer = |pair: &mut Pair, peer, card: &Value| {
                assert_eq!(pair.answer(card, "once")["reply"], "ok");
                asking::receipt(&project_reply(&mut pair.service, &mut pair.log, peer))
            };
            let (one, two) = if teammate_first {
                let one = answer(pair, TOOL, &first);
                let second = second.unwrap_or_else(|| teammate_card(pair, &partial));
                (one, answer(pair, TOOL + 1, &second))
            } else {
                let two = answer(pair, TOOL + 1, &second.unwrap());
                (answer(pair, TOOL, &first), two)
            };
            assert!(two["tasks"][1]["refusal"].is_string(), "{two}");
            let model = other["model"].as_str().unwrap();
            for (task, model) in [
                (&one["tasks"][0], model),
                (&one["tasks"][1], MODEL),
                (&two["tasks"][0], model),
            ] {
                let child = task["child"].as_str().unwrap();
                work.opens(child, 1, model);
                work.finishes(child, 1);
            }
            finish_report(&mut work, 2);
            let choice = replacing(&work, 0, 0, as_reviewer(asking::assign("opencode"), has_role));
            let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("default", &[choice])));
            assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
        }
    }
}

#[test]
fn overlapping_approvals_leave_the_refused_twin_its_limit_in_either_order() {
    for has_role in [true, false] {
        for access in ["parent", "files-only"] {
            for teammate_first in [true, false] {
                for during_checks in [false, true] {
                    check_twin_approvals(has_role, access, teammate_first, during_checks);
                }
            }
        }
    }
}

fn check_twin_approvals(has_role: bool, access: &str, teammate_first: bool, during_checks: bool) {
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let mut work = failed_group(&[reader.clone(), reader]);
    let missing = as_reviewer(
        with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
        has_role,
    );
    let writer = as_reviewer(asking::asks("opencode", access), has_role);
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    let writer = replacing(&work, 0, 0, writer);
    let missing = replacing(&work, 0, 1, missing);
    let one = vec![writer, missing.clone(), asking::assign("fake")];
    let two = vec![other, missing];
    let first = group_card(&mut work, "replace", &one);
    let second = teammate_card(&mut work.pair, &two);
    let mut order = [(TOOL, first, one), (TOOL + 1, second, two)];
    if teammate_first {
        order.reverse();
    }
    let pair = &mut work.pair;
    let mut release = during_checks.then(|| hold_approval(pair, order[1].0, &order[1].1));
    let mut started = Vec::new();
    for (position, (peer, card, choices)) in order.into_iter().enumerate() {
        if position == 1
            && let Some(release) = release.take()
        {
            release(&mut pair.service);
        } else {
            assert_eq!(pair.answer(&card, "once")["reply"], "ok");
        }
        let reply = project_reply(&mut pair.service, &mut pair.log, peer);
        if position == 1 && reply["ok"] == false {
            refused(&reply, "couldn’t confirm the person’s choice");
            continue;
        }
        let given = asking::receipt(&reply);
        assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
        started.push((given, choices));
    }
    for (given, choices) in started {
        for (index, choice) in choices.iter().enumerate().filter(|(index, _)| *index != 1) {
            let child = given["tasks"][index]["child"].as_str().unwrap();
            work.opens(child, 1, choice["model"].as_str().unwrap());
            work.finishes(child, 1);
        }
    }
    finish_report(&mut work, 2);
    let choice = replacing(&work, 0, 1, as_reviewer(asking::assign("opencode"), has_role));
    let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("default", &[choice])));
    assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
}

#[test]
fn a_partial_approval_cannot_replace_the_remaining_twin_after_its_reader_was_replaced() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut work = failed_group_in(&[reader.clone(), reader.clone()], true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let mut missing = reader;
        missing.as_object_mut().unwrap().remove("access");
        missing["files"] = json!(["text"]);
        let writer = replacing(&work, 0, 0, writer);
        let refused_twin = replacing(&work, 0, 1, missing.clone());
        let first = group_card(&mut work, "writer", &[writer, refused_twin, asking::assign("fake")]);
        let other = named(
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
            "researcher",
        );
        let other = replacing(&work, 0, 0, other);
        let missing = replacing(&work, 0, 1, missing);
        let pair = &mut work.pair;
        let second = teammate_card(pair, &[other, missing]);
        let started = allow_group(&mut work, &first);
        assert_eq!(started["tasks"][0]["access"], "parent", "{started}");
        assert!(started["tasks"][1]["refusal"].is_string(), "{started}");
        assert_eq!(standing_limits(&work), 1);
        let pair = &mut work.pair;
        let before = asking::tasks(pair);
        assert_eq!(pair.answer(&second, "once")["reply"], "ok");
        let reply = project_reply(&mut pair.service, &mut pair.log, TOOL + 1);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(asking::tasks(pair), before);
        assert_eq!(standing_limits(&work), 1);
    }
}

#[test]
fn withdrawing_one_twin_leaves_the_other_its_own_retry() {
    for (approve, before_answer) in [(false, false), (true, false), (true, true)] {
        let mut work = failed_group_in(&[asking::assign("fake"), asking::assign("fake")], true);
        let first = replacing(&work, 0, 0, copies::copying(&json!({})));
        let second = replacing(&work, 0, 1, asking::assign("fake"));
        let pair = &mut work.pair;
        std::fs::write(pair.project.join("text"), "original").unwrap();
        copies::repository(&pair.project);
        pair.service.hold_copies_for_test(true);
        let first = asking::request("first", &[first]);
        let call = tool(pair, "main", "delegate", first);
        let outcome = pair
            .service
            .handle_request_from(TOOL + 1, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        assert!(
            pair.until("the first copy begins", |p| !p.copies().is_empty())
                .is_empty()
        );
        if approve {
            asking::ask_before(pair);
        }
        let request = asking::request("second", std::slice::from_ref(&second));
        let card = if approve {
            Some(asking::card(pair, request))
        } else {
            pair.begins(request);
            None
        };
        let release = (!before_answer).then(|| {
            if let Some(card) = &card {
                assert_eq!(pair.answer(card, "once")["reply"], "ok");
            }
            pair.service.hold_assignment_for_test(TOOL, false).unwrap()
        });
        pair.service.end_copies_as_changing_for_test();
        pair.service.hold_copies_for_test(false);
        let first = project_reply(&mut pair.service, &mut pair.log, TOOL + 1);
        assert_eq!(first["ok"], false, "{first}");
        if let Some(release) = release {
            release(&mut pair.service);
        } else {
            assert_eq!(pair.answer(&card.unwrap(), "once")["reply"], "ok");
        }
        let given = asking::receipt(&pair.next());
        assert!(given["tasks"][0]["child"].is_string(), "{given}");
        assert_eq!(
            work.text(
                "SELECT value FROM meta WHERE key='task_retry:'||?1",
                second["replaces_task"].as_str().unwrap()
            ),
            given["tasks"][0]["task"]
        );
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    }
}

#[test]
fn a_second_approval_cannot_displace_a_retry_that_is_preparing_its_copy() {
    let mut work = failed_group_in(&[asking::assign("fake")], true);
    let copy = replacing(&work, 0, 0, copies::copying(&json!({})));
    let retry = replacing(&work, 0, 0, asking::assign("fake"));
    let pair = &mut work.pair;
    std::fs::write(pair.project.join("text"), "original").unwrap();
    copies::repository(&pair.project);
    asking::ask_before(pair);
    let copy = asking::request("copy", &[copy]);
    let call = tool(pair, "main", "delegate", copy.clone());
    let outcome = pair
        .service
        .handle_request_from(TOOL + 1, false, true, Some(pair.peer), &call, &mut pair.log);
    let first = outcome
        .broadcasts
        .into_iter()
        .find(|event| event.message["event"] == "request")
        .unwrap();
    let second = asking::card(pair, asking::request("second", &[retry]));
    pair.service.hold_copies_for_test(true);
    assert_eq!(pair.answer(&first.message, "once")["reply"], "ok");
    assert!(
        pair.until("the first copy begins", |p| !p.copies().is_empty())
            .is_empty()
    );
    assert_eq!(pair.answer(&second, "once")["reply"], "ok");
    assert!(pair.service.hold_assignment_for_test(TOOL, false).is_none());
    refused(&pair.next(), "The original task is unavailable");
    assert_eq!(asking::tasks(pair), 1);
    pair.service.hold_copies_for_test(false);
    let given = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL + 1));
    assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    assert_eq!(
        work.text(
            "SELECT t.id FROM tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE m.value=?1",
            given["tasks"][0]["task"].as_str().unwrap()
        ),
        copy["assignments"][0]["replaces_task"]
    );
}

#[test]
fn a_late_copy_refusal_cannot_retire_the_other_reviewers_limit() {
    for failed in [0, 1] {
        let reader = named(asking::asks("opencode", "files-only"), "reviewer");
        let mut work = failed_group_in(&[reader.clone(), reader], true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let writer = named(asking::asks("opencode", "parent"), "reviewer");
        let mut writers = [0, 1].map(|position| replacing(&work, 0, position, writer.clone()));
        writers[failed]["workspace"] = json!({"type":"copy","compare_with":"0".repeat(40)});
        let first = group_card(&mut work, "replace", &writers);
        let other = named(asking::asks("opencode", "files-only"), "researcher");
        let other = if failed == 1 {
            replacing(&work, 0, 1, other)
        } else {
            other
        };
        let mut missing = named(asking::assign("opencode"), "reviewer");
        missing["files"] = json!(["text"]);
        let missing = replacing(&work, 0, 0, missing);
        let pair = &mut work.pair;
        let second = teammate_card(pair, &[other.clone(), missing]);
        assert_eq!(pair.answer(&second, "once")["reply"], "ok");
        let early = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL + 1));
        assert!(early["tasks"][1]["refusal"].is_string(), "{early}");
        let held = "tasks t JOIN meta m ON m.key='message_member:'||t.id
            JOIN tasks source ON source.id=m.value->>'$.kept'
            WHERE m.value->>'$.claim'='limit' AND t.replaced_turn IS NULL AND source.replaced_turn IS NULL";
        assert_eq!(pair.count(held), 1);
        let before = asking::tasks(pair);
        assert_eq!(pair.answer(&first, "once")["reply"], "ok");
        let reply = project_reply(&mut pair.service, &mut pair.log, TOOL);
        if failed == 1 {
            assert_eq!(reply["ok"], false, "{reply}");
            assert_eq!(asking::tasks(pair), before);
            assert_eq!(pair.count("tasks WHERE replaced_turn=2"), 1);
        } else {
            let later = asking::receipt(&reply);
            assert!(
                later["tasks"][failed]["refusal"]
                    .as_str()
                    .unwrap()
                    .contains("Commit 0000000"),
                "{later}"
            );
            let child = later["tasks"][1 - failed]["child"].as_str().unwrap();
            work.opens(child, 1, writer["model"].as_str().unwrap());
            work.finishes(child, 1);
        }
        let child = early["tasks"][0]["child"].as_str().unwrap();
        work.opens(child, 1, other["model"].as_str().unwrap());
        work.finishes(child, 1);
        finish_report(&mut work, 2);
        assert_eq!((standing_limits(&work), work.pair.count(held)), (1, 1));
        let choice = replacing(&work, 0, 0, named(asking::assign("opencode"), "reviewer"));
        let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("default", &[choice])));
        assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
    }
}

#[test]
fn a_late_copy_refusal_keeps_the_reader_displaced_by_a_teammate() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let mut work = failed_group_in(&[reader], true);
    std::fs::write(work.pair.project.join("text"), "original").unwrap();
    copies::repository(&work.pair.project);
    let mut writer = named(asking::asks("opencode", "parent"), "reviewer");
    writer["workspace"] = json!({"type":"copy","compare_with":"0".repeat(40)});
    let first = group_card(&mut work, "replace", &[writer, asking::assign("fake")]);
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    let other = replacing(&work, 0, 0, other);
    let pair = &mut work.pair;
    let second = teammate_card(pair, std::slice::from_ref(&other));
    assert_eq!(pair.answer(&second, "once")["reply"], "ok");
    let early = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL + 1));
    assert_eq!(standing_limits(&work), 0);
    let later = allow_group(&mut work, &first);
    assert!(
        later["tasks"][0]["refusal"]
            .as_str()
            .unwrap()
            .contains("Commit 0000000"),
        "{later}"
    );
    for (task, model) in [
        (&early["tasks"][0], other["model"].as_str().unwrap()),
        (&later["tasks"][1], MODEL),
    ] {
        let child = task["child"].as_str().unwrap();
        work.opens(child, 1, model);
        work.finishes(child, 1);
    }
    finish_report(&mut work, 2);
    assert_eq!(
        work.pair.count(
            "tasks t JOIN meta m ON m.key='message_member:'||t.id
         JOIN tasks source ON source.id=m.value->>'$.kept'
         WHERE m.value->>'$.claim'='limit' AND t.replaced_turn IS NULL AND source.replaced_turn=2"
        ),
        1
    );
    let choice = named(asking::assign("opencode"), "reviewer");
    let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("default", &[choice])));
    assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
}

#[test]
fn an_approved_pair_replaces_the_same_two_choices_only_if_the_competing_retries_withdraw() {
    for (withdraw, during_copy) in [(true, false), (false, false), (false, true)] {
        let mut work = failed_group_in(&vec![asking::asks("opencode", "parent"); 3], true);
        let copy = with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}}));
        let copies = [0, 1].map(|position| replacing(&work, 0, position, copy.clone()));
        let others = [2, 0].map(|position| replacing(&work, 0, position, asking::asks("opencode", "files-only")));
        let pair = &mut work.pair;
        let originals = [0, 1, 2].map(|position| {
            pair.db
                .query_row("SELECT id FROM tasks WHERE position=?1", [position], |row| {
                    row.get::<_, String>(0)
                })
                .unwrap()
        });
        std::fs::write(pair.project.join("text"), "original").unwrap();
        copies::repository(&pair.project);
        pair.service.hold_copies_for_test(true);
        let card = asking::card(pair, asking::request("other", &others));
        assert!(card["detail"].as_str().unwrap().starts_with("Requested:"), "{card}");
        let call = tool(pair, "main", "delegate", asking::request("retry", &copies));
        let peer = TOOL + 1;
        let outcome = pair
            .service
            .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        assert!(pair.until("the retries begin", |p| !p.copies().is_empty()).is_empty());
        let early = during_copy.then(|| {
            assert_eq!(pair.answer(&card, "once")["reply"], "ok");
            let reply = pair.next();
            assert_eq!(reply["ok"], false, "{reply}");
            assert_eq!(asking::tasks(pair), 3);
            reply
        });
        if withdraw {
            pair.service.end_copies_as_changing_for_test();
        }
        pair.service.hold_copies_for_test(false);
        let first = project_reply(&mut pair.service, &mut pair.log, peer);
        let second = early.unwrap_or_else(|| {
            assert_eq!(pair.answer(&card, "once")["reply"], "ok");
            pair.next()
        });
        let (started, refused) = if withdraw { (second, first) } else { (first, second) };
        assert_eq!(refused["ok"], false, "{refused}");
        let given = asking::receipt(&started);
        assert_eq!(given["tasks"].as_array().unwrap().len(), 2, "{given}");
        assert!(
            given["tasks"][0]["child"].is_string() && given["tasks"][1]["child"].is_string(),
            "{given}"
        );
        assert_eq!(pair.count("tasks WHERE replaced_turn=2"), if withdraw { 2 } else { 0 });
        assert_eq!(
            pair.count("meta WHERE key GLOB 'task_retry:*'"),
            if withdraw { 0 } else { 2 }
        );
        let (link, positions) = if withdraw {
            ("task_replaced_by:", [2, 0])
        } else {
            ("task_retry:", [0, 1])
        };
        for (index, source) in positions.into_iter().enumerate() {
            let target = work.text(
                "SELECT value FROM meta WHERE key=?1",
                &format!("{link}{}", originals[source]),
            );
            assert_eq!(given["tasks"][index]["task"], target, "{given}");
        }
    }
}

fn refuse_dependent_copy(work: &mut Working, key: &str, start: Value, mut copy: Value) -> String {
    copy["after"] = json!([2]);
    let missing = with("fake", &json!({"access":"parent","workspace":{"type":"copy"}}));
    let [_, refused] = approve_with_refusals(work, key, [start, missing, copy]);
    refused
}

fn approve_with_refusals(work: &mut Working, key: &str, choices: [Value; 3]) -> [String; 2] {
    let card = group_card(work, key, &choices);
    let given = allow_group(work, &card);
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, choices[0]["model"].as_str().unwrap());
    work.finishes(child, 1);
    [1, 2].map(|index| {
        let task = &given["tasks"][index];
        assert!(task["refusal"].is_string(), "{given}");
        task["task"].as_str().unwrap().to_owned()
    })
}

fn standing_reader(work: &Working) -> String {
    work.text(
        "SELECT id FROM tasks WHERE instance=?1 AND state='failed' AND system_copy IS NULL AND replaced_turn IS NULL",
        "opencode",
    )
}

fn check_standing_reader(work: &Working, refused: &str) {
    check_reader_limit(work, refused, &standing_reader(work));
}

fn check_reader_limit(work: &Working, refused: &str, reader: &str) {
    assert_eq!(limit_source(work, refused), reader);
}

fn limit_source(work: &Working, refused: &str) -> String {
    work.text(
        "SELECT value->>'$.kept' FROM meta WHERE key='message_member:'||?1 AND value->>'$.claim'='limit'
         AND value->>'$.access'='files-only'",
        refused,
    )
}

fn missing_reviewer(has_role: bool) -> Value {
    as_reviewer(
        with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
        has_role,
    )
}

fn readers_and_teammate(has_role: bool, twin: bool) -> (Working, [Value; 3], [Value; 3]) {
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let mut group = vec![reader; if twin { 2 } else { 1 }];
    group.push(asking::assign("fake"));
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    let work = failed_group(&group);
    let other = replacing(&work, 0, 0, other);
    let missing = missing_reviewer(has_role);
    let missing_reader = if twin {
        replacing(&work, 0, 1, missing.clone())
    } else {
        missing.clone()
    };
    let missing_fake = with("fake", &json!({"access":"parent","workspace":{"type":"copy"}}));
    let teammate = replacing(&work, 0, group.len() - 1, named(asking::assign("fake"), "researcher"));
    (
        work,
        [other, missing_reader.clone(), missing_fake],
        [teammate, missing_reader, missing],
    )
}

fn replace_teammate_after_displacing_reader(has_role: bool, twin: bool) -> Working {
    let (mut work, research, teammate) = readers_and_teammate(has_role, twin);
    let original = (!twin).then(|| standing_reader(&work));
    let [first, _] = approve_with_refusals(&mut work, "partial", research);
    assert_eq!(standing_limits(&work), i64::from(twin));
    let source = original.unwrap_or_else(|| standing_reader(&work));
    let [second, third] = approve_with_refusals(&mut work, "teammate", teammate);
    finish_report(&mut work, 2);
    assert_eq!(
        work.pair.count("tasks WHERE state='failed' AND replaced_turn IS NULL"),
        i64::from(twin)
    );
    if twin {
        assert_eq!(standing_reader(&work), source);
    }
    for refused in [first, second, third] {
        check_reader_limit(&work, &refused, &source);
    }
    work
}

#[test]
fn a_fresh_approval_replacing_a_teammate_keeps_both_refusals_with_the_remaining_reader() {
    for has_role in [true, false] {
        let mut work = replace_teammate_after_displacing_reader(has_role, true);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let mut choices = vec![replacing(&work, 0, 1, writer.clone())];
        if !has_role {
            choices.push(asking::assign("fake"));
        }
        let card = group_card(&mut work, "grant", &choices);
        approve_writers(&mut work, &card, &choices);
        check_reader_replaced(&mut work, writer, 3);
        let default = as_reviewer(asking::assign("opencode"), has_role);
        let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
        assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "parent", "{reply}");
    }
}

#[test]
fn a_fresh_approval_replacing_a_teammate_keeps_the_only_displaced_readers_limit() {
    for has_role in [true, false] {
        let mut work = replace_teammate_after_displacing_reader(has_role, false);
        let default = as_reviewer(asking::assign("opencode"), has_role);
        let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
        assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "files-only", "{reply}");
    }
}

#[test]
fn a_card_shown_before_a_reader_was_displaced_cannot_replace_a_teammate() {
    for has_role in [true, false] {
        for twin in [true, false] {
            let (mut work, research, mut teammate) = readers_and_teammate(has_role, twin);
            teammate[2] = replacing(&work, 0, 0, missing_reviewer(has_role));
            let stale = group_card(&mut work, "teammate", &teammate);
            let pair = &mut work.pair;
            let first = teammate_card(pair, &research);
            assert_eq!(pair.answer(&first, "once")["reply"], "ok");
            let given = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL + 1));
            assert!(given["tasks"][0]["child"].is_string(), "{given}");
            assert_eq!(standing_limits(&work), i64::from(twin));
            let pair = &mut work.pair;
            let before = asking::tasks(pair);
            assert_eq!(pair.answer(&stale, "once")["reply"], "ok");
            let reply = pair.next();
            assert_eq!(reply["ok"], false, "{reply}");
            assert_eq!(asking::tasks(pair), before);
        }
    }
}

#[test]
fn a_fresh_approval_displacing_the_last_reader_keeps_its_limit_on_both_refusals() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut work = failed_group(&[reader.clone(), reader]);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let mut choices = vec![replacing(&work, 0, 0, writer)];
        if !has_role {
            choices.push(asking::assign("fake"));
        }
        approve_choices(&mut work, "replace", &choices, None);
        assert_eq!(standing_limits(&work), 1);
        let source = standing_reader(&work);
        let other = named(asking::asks("opencode", "files-only"), "researcher");
        let missing = missing_reviewer(has_role);
        let other = replacing(&work, 0, 1, other);
        let refused = approve_with_refusals(&mut work, "partial", [other, missing.clone(), missing]);
        finish_report(&mut work, 2);
        assert_eq!(standing_limits(&work), 0);
        for task in refused {
            check_reader_limit(&work, &task, &source);
        }
        let default = as_reviewer(asking::assign("opencode"), has_role);
        let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
        assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "files-only", "{reply}");
    }
}

#[test]
fn a_refused_system_copy_keeps_the_standing_readers_limit_until_that_reader_is_replaced() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let copy = as_reviewer(experiment(), has_role);
        let mut work = failed_group(&[reader.clone(), reader, copy.clone()]);
        let other = named(asking::asks("opencode", "files-only"), "researcher");
        let other = replacing(&work, 0, 0, other);
        let copy = replacing(&work, 0, 2, copy);
        let refused = refuse_dependent_copy(&mut work, "partial", other, copy);
        finish_report(&mut work, 2);
        assert_eq!(standing_limits(&work), 1);
        check_standing_reader(&work, &refused);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let choices = [
            replacing(&work, 0, 1, writer.clone()),
            replacing(&work, 0, 2, asking::assign("fake")),
        ];
        let card = group_card(&mut work, "replace", &choices);
        approve_writers(&mut work, &card, &choices);
        check_reader_replaced(&mut work, writer, 1);
        let default = as_reviewer(asking::assign("opencode"), has_role);
        let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
        assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "parent", "{reply}");
    }
}

#[test]
fn a_refused_system_copy_cannot_borrow_a_reader_replaced_earlier_on_the_turn() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let copy = as_reviewer(experiment(), has_role);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        for (one, two) in [(&reader, &reader), (&reader, &writer), (&writer, &reader)] {
            let mut work = failed_group(&[one.clone(), two.clone(), copy.clone()]);
            let chosen = replacing(&work, 0, usize::from(two == &writer), writer.clone());
            let copy = replacing(&work, 0, 2, copy.clone());
            refuse_dependent_copy(&mut work, "first", chosen, copy.clone());
            let remaining = "tasks WHERE state='failed' AND system_copy IS NULL AND replaced_turn IS NULL";
            assert_eq!(work.pair.count(remaining), 1);
            let refused = refuse_dependent_copy(&mut work, "second", asking::assign("fake"), copy.clone());
            finish_report(&mut work, 2);
            assert_eq!(work.pair.count(remaining), 1);
            check_standing_reader(&work, &refused);
            asking::ask_before(&mut work.pair);
            let default = as_reviewer(asking::assign("opencode"), has_role);
            let card = group_card(&mut work, "default", &[default]);
            let given = allow_group(&mut work, &card);
            assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
        }
    }
}

enum RefusalOrder {
    DuringCopy,
    TeammateFirst,
    RefusalsFirst,
    Sequential,
}

fn overlapping_refusals(has_role: bool, order: RefusalOrder) {
    let late = matches!(order, RefusalOrder::DuringCopy);
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let mut work = failed_group_in(&[reader.clone(), reader], late);
    let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
    let mut missing = as_reviewer(
        with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
        has_role,
    );
    let first = if late {
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let mut copy = writer.clone();
        copy["workspace"] = json!({"type":"copy","compare_with":"0".repeat(40)});
        missing = as_reviewer(asking::assign("opencode"), has_role);
        missing["files"] = json!(["text"]);
        let copy = replacing(&work, 0, 1, copy);
        group_card(&mut work, "replace", &[copy, asking::assign("fake")])
    } else {
        let first = if matches!(order, RefusalOrder::TeammateFirst) {
            missing.clone()
        } else {
            replacing(&work, 0, 0, missing.clone())
        };
        let second = replacing(&work, 0, 1, missing.clone());
        group_card(&mut work, "two", &[asking::assign("fake"), first, second])
    };
    let other = replacing(&work, 0, 0, named(asking::asks("opencode", "files-only"), "researcher"));
    let missing = if late { missing } else { replacing(&work, 0, 1, missing) };
    let pair = &mut work.pair;
    let assignments = [other.clone(), missing];
    let second = (!matches!(order, RefusalOrder::Sequential)).then(|| teammate_card(pair, &assignments));
    let first_receipt = matches!(order, RefusalOrder::RefusalsFirst | RefusalOrder::Sequential).then(|| {
        assert_eq!(pair.answer(&first, "once")["reply"], "ok");
        let given = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL));
        assert_eq!(
            pair.count(
                "(SELECT DISTINCT value->>'$.kept' FROM meta
                WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit' AND value->>'$.kept' IS NOT NULL)"
            ),
            2
        );
        given
    });
    let second = second.unwrap_or_else(|| teammate_card(pair, &assignments));
    if late {
        pair.service.hold_copies_for_test(true);
        assert_eq!(pair.answer(&first, "once")["reply"], "ok");
        let deadline = Instant::now() + LIMIT;
        loop {
            assert!(Instant::now() < deadline, "the copy begins");
            let wake = pair.service.on_wake(&mut pair.log);
            assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
            if wake.broadcasts.iter().any(|event| {
                event.message["event"] == "note"
                    && event.message["thread"] == pair.caller
                    && event.message["turn"] == 2
                    && event.message["progress"] == true
            }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(pair.answer(&second, "once")["reply"], "ok");
    let teammate = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL + 1));
    assert!(teammate["tasks"][1]["refusal"].is_string(), "{teammate}");
    let refusals = first_receipt.unwrap_or_else(|| {
        if late {
            pair.service.hold_copies_for_test(false);
        } else {
            assert_eq!(pair.answer(&first, "once")["reply"], "ok");
        }
        asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL))
    });
    let started = if late {
        assert!(
            refusals["tasks"][0]["refusal"]
                .as_str()
                .unwrap()
                .contains("Commit 0000000"),
            "{refusals}"
        );
        1
    } else {
        for index in [1, 2] {
            assert!(refusals["tasks"][index]["refusal"].is_string(), "{refusals}");
        }
        0
    };
    for (task, model) in [
        (&teammate["tasks"][0], other["model"].as_str().unwrap()),
        (&refusals["tasks"][started], MODEL),
    ] {
        let child = task["child"].as_str().unwrap();
        work.opens(child, 1, model);
        work.finishes(child, 1);
    }
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 1);
    for receipt in [&teammate, &refusals] {
        for task in receipt["tasks"].as_array().unwrap() {
            if task["refusal"].is_string() {
                check_standing_reader(&work, task["task"].as_str().unwrap());
            }
        }
    }
    let mut choices = vec![replacing(&work, 0, 1, writer)];
    if !has_role {
        choices.push(asking::assign("fake"));
    }
    approve_choices(&mut work, "grant", &choices, None);
    finish_report(&mut work, 3);
    assert_eq!(standing_limits(&work), 0);
    let remaining = work.pair.count(
        "tasks t JOIN meta m ON m.key='message_member:'||t.id
         WHERE m.value->>'$.claim'='limit' AND t.replaced_turn IS NULL",
    );
    let default = as_reviewer(asking::assign("opencode"), has_role);
    let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
    let given = asking::receipt(&reply);
    assert_eq!(
        (remaining, given["tasks"][0]["access"].as_str()),
        (0, Some("parent")),
        "{given}"
    );
}

#[test]
fn replacing_the_last_reader_clears_overlapping_refusals_after_a_copy_fails() {
    for has_role in [true, false] {
        overlapping_refusals(has_role, RefusalOrder::DuringCopy);
    }
}

#[test]
fn replacing_the_last_reader_clears_overlapping_refusals_after_a_teammate_starts() {
    for has_role in [true, false] {
        overlapping_refusals(has_role, RefusalOrder::TeammateFirst);
    }
}

#[test]
fn a_teammate_displacing_a_reader_keeps_its_saved_refusals_with_the_remaining_twin() {
    for has_role in [true, false] {
        for order in [RefusalOrder::RefusalsFirst, RefusalOrder::Sequential] {
            overlapping_refusals(has_role, order);
        }
    }
}

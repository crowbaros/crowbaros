use super::*;

#[test]
fn a_writer_keeps_its_own_replacement_when_a_sibling_limits_access() {
    for from in [0, 1] {
        for at in [0, 1] {
            check_limited_writer(from, at, Writer::Idle, false);
        }
    }
}

#[test]
fn a_busy_writer_never_becomes_the_source_of_a_readers_limit() {
    for from in [0, 1] {
        for at in [0, 1] {
            for state in [Writer::BusyBeforeApproval, Writer::BusyDuringChecks] {
                for explicit in [false, true] {
                    check_limited_writer(from, at, state, explicit);
                }
            }
        }
    }
}

fn check_limited_writer(from: usize, at: usize, state: Writer, explicit: bool) {
    let writer = asking::asks("opencode", "parent");
    let mut original = vec![asking::asks("opencode", "files-only")];
    original.insert(from, writer.clone());
    let mut work = failed_group(&original);
    let child = work.text("SELECT child_thread FROM tasks WHERE limited_to=?1", "parent");
    let source = work.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let reader = work.text("SELECT id FROM tasks WHERE limited_to=?1", "files-only");
    if state == Writer::BusyBeforeApproval {
        message_child(&mut work, &child);
    }
    let mut returning = replacing(&work, 0, from, with("opencode", &json!({"continue_child":child})));
    if explicit {
        returning["access"] = json!("parent");
    }
    let mut choices = vec![replacing(&work, 0, 1 - from, writer.clone())];
    choices.insert(at, returning.clone());
    let card = group_card(&mut work, "replace", &choices);
    let given = if state == Writer::BusyDuringChecks {
        let release = overlaps::hold_approval(&mut work.pair, TOOL, &card);
        message_child(&mut work, &child);
        release(&mut work.pair.service);
        asking::receipt(&work.pair.next())
    } else {
        allow_group(&mut work, &card)
    };
    let fresh = &given["tasks"][1 - at];
    let continued = &given["tasks"][at];
    assert_eq!(fresh["access"], "parent", "{given}");
    let successor = "SELECT coalesce((SELECT value FROM meta WHERE key='task_replaced_by:'||?1),'missing')";
    assert_eq!(work.text(successor, &reader), fresh["task"], "{given}");
    if state == Writer::Idle {
        assert_eq!(continued["child"], child, "{given}");
        assert_eq!(work.text(successor, &source), continued["task"]);
        return;
    }
    assert!(continued["refusal"].as_str().unwrap().contains("busy"), "{given}");
    assert_eq!(
        work.pair.count("tasks WHERE state='failed' AND replaced_turn IS NULL"),
        1
    );
    assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
    assert_eq!(
        work.pair
            .count("meta WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit'"),
        0
    );
    work.prompt_in(&child, 2).unwrap();
    work.finishes(&child, 2);
    let same_turn = group_card(&mut work, "same-turn", std::slice::from_ref(&returning));
    assert!(
        same_turn["detail"]
            .as_str()
            .unwrap()
            .contains("This is more than you chose for it: Files only"),
        "{same_turn}"
    );
    assert_eq!(work.pair.answer(&same_turn, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let sibling = fresh["child"].as_str().unwrap();
    work.opens(sibling, 1, writer["model"].as_str().unwrap());
    work.finishes(sibling, 1);
    finish_report(&mut work, 2);
    let retry = asking::receipt(&asking::reply(&mut work.pair, asking::request("later", &[returning])));
    assert_eq!(retry["tasks"][0]["child"], child, "{retry}");
    assert_eq!(retry["tasks"][0]["access"], "parent", "{retry}");
    assert_eq!(
        work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", &source),
        retry["tasks"][0]["task"]
    );
}

fn kept_source(work: &Working) -> String {
    work.text(
        "SELECT value->>'$.kept' FROM meta WHERE key GLOB 'message_member:*' AND value->>'$.claim'=?1",
        "limit",
    )
}

#[test]
fn a_displaced_reader_keeps_its_limit_separate_from_a_writer() {
    for has_role in [false, true] {
        let mut sources =
            ["files-only", "parent"].map(|access| as_reviewer(asking::asks("opencode", access), has_role));
        for at in 0..2 {
            let mut work = failed_group(&sources);
            let reader = work.text("SELECT id FROM tasks WHERE limited_to=?1", "files-only");
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            let other = replacing(&work, 0, 1 - at, other);
            let missing = replacing(&work, 0, at, missing_reviewer_for_test(has_role));
            approve_choices(&mut work, "partial", &[other, missing], Some(1));
            assert_eq!(kept_source(&work), reader, "{sources:?}");
            sources.reverse();
        }
    }
}

#[test]
fn a_refused_assignment_keeps_the_narrowest_original_grant() {
    for order in [0, 1] {
        let mut originals = [
            asking::asks("opencode", "parent"),
            asking::asks("opencode", "files-only"),
        ];
        originals.swap(0, order);
        let mut work = failed_group(&originals);
        assert_eq!(
            work.pair
                .db
                .execute("UPDATE tasks SET limited_to='commands' WHERE limited_to='parent'", [])
                .unwrap(),
            1
        );
        let missing = replacing(&work, 0, order, missing_reviewer_for_test(false));
        let card = group_card(&mut work, "other", &[asking::assign("fake"), missing]);
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][1]["refusal"].is_string());
        let reader = work.text(
            "SELECT id FROM tasks WHERE state='failed' AND limited_to=?1",
            "files-only",
        );
        assert_eq!(kept_source(&work), reader, "{order}");
    }
}

#[test]
fn a_change_of_mode_cannot_give_two_reviewers_one_writers_access() {
    for has_role in [false, true] {
        for change in [false, true] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group(&[reader]);
            let writer = replacing(&work, 0, 0, as_reviewer(asking::asks("opencode", "parent"), has_role));
            let card = group_card(&mut work, "replace", std::slice::from_ref(&writer));
            let first = allow_group(&mut work, &card);
            fail(&mut work, &first["tasks"][0], writer["model"].as_str().unwrap());
            if change {
                asking::parent_reports(&mut work, HarnessKind::OpenCode, "ask-first");
            }
            let fresh = as_reviewer(asking::assign("opencode"), has_role);
            let retry = replacing(&work, 1, 0, fresh.clone());
            let card = group_card(&mut work, "both", &[retry, fresh]);
            let given = allow_group(&mut work, &card);
            assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
            assert_eq!(given["tasks"][1]["access"], "files-only", "{given}");
            let link = if has_role && change {
                "task_replaced_by:"
            } else {
                "task_retry:"
            };
            assert_eq!(
                work.text(
                    &format!("SELECT value FROM meta WHERE key='{link}'||?1"),
                    first["tasks"][0]["task"].as_str().unwrap(),
                ),
                given["tasks"][0]["task"]
            );
        }
    }
}

#[test]
fn a_refused_system_copy_keeps_the_chosen_reviewers_placement() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
    install_copy_tools(&mut work.pair);
    std::fs::write(work.pair.project.join("text"), "original").unwrap();
    copies::repository(&work.pair.project);
    send_team(&mut work, "parent");
    refresh_parent(&mut work.pair);
    let missing = with(
        "fake",
        &json!({"access":"parent","workspace":{"type":"copy","compare_with":"0".repeat(40)}}),
    );
    let reviewer = named(experiment(), "reviewer");
    let mut dependent = reviewer.clone();
    dependent["after"] = json!([1]);
    let card = group_card(&mut work, "both", &[missing, dependent, asking::assign("fake")]);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.contains("In a system copy") && !detail.contains("Won’t start"),
        "{card}"
    );
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let source = given["tasks"][1]["task"].as_str().unwrap();
    let child = given["tasks"][2]["child"].as_str().unwrap();
    work.opens(child, 1, MODEL);
    work.finishes(child, 1);
    finish_report(&mut work, 2);
    let ordinary = replacing(&work, 0, 1, named(asking::asks("opencode", "parent"), "reviewer"));
    let card = group_card(&mut work, "ordinary", &[ordinary]);
    assert!(card["detail"].as_str().unwrap().contains("System copy"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let retry = asking::request("retry", &[replacing(&work, 0, 1, reviewer.clone())]);
    let call = tool(&work.pair, "main", "delegate", retry);
    let given = asking::receipt(&work.pair.response(&call));
    let started = &given["tasks"][0];
    assert_eq!(started["system_copy"]["state"], "preparing", "{given}");
    assert_eq!(started["access"], "files-only", "{given}");
    assert_eq!(
        work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", source),
        started["task"]
    );
    let next = group_card(&mut work, "extra", &[reviewer]);
    assert!(next["detail"].as_str().unwrap().contains("Requested:"), "{next}");
}

#[test]
fn a_displaced_limit_cannot_move_to_a_reader_with_a_different_grant() {
    let reader = asking::asks("opencode", "files-only");
    let mut work = failed_group(&[reader.clone(), reader.clone()]);
    assert_eq!(
        work.pair
            .db
            .execute("UPDATE tasks SET limited_to='commands' WHERE state='failed'", [])
            .unwrap(),
        2
    );
    let [first, second] = [0, 1].map(|at| replacing(&work, 0, at, missing_reviewer_for_test(false)));
    let card = group_card(&mut work, "two", &[asking::assign("fake"), first, second]);
    let given = allow_group(&mut work, &card);
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, MODEL);
    work.finishes(child, 1);
    let narrow = replacing(&work, 0, 0, reader.clone());
    let card = group_card(&mut work, "narrow", &[narrow]);
    let given = allow_group(&mut work, &card);
    let task = &given["tasks"][0];
    assert_eq!(task["access"], "files-only", "{given}");
    fail(&mut work, task, reader["model"].as_str().unwrap());
    finish_report(&mut work, 2);
    let source = work.text(
        "SELECT id FROM tasks WHERE replaced_turn IS NULL AND limited_to=?1 AND state='failed'",
        "commands",
    );
    let links = "SELECT value->>'$.kept' FROM meta m JOIN tasks t ON m.key='message_member:'||t.id
        WHERE value->>'$.claim'='limit' AND value->>'$.access'=?1 AND t.replaced_turn IS NULL";
    assert_eq!(work.text(links, "commands"), source);
    let child = task["child"].as_str().unwrap();
    message_child(&mut work, child);
    work.opens(child, 2, reader["model"].as_str().unwrap());
    let busy = replacing(&work, 2, 0, with("opencode", &json!({"continue_child":child})));
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    approve_choices(&mut work, "displace", &[other, busy], Some(1));
    assert_eq!(work.text(links, "commands"), source);
    work.finishes(child, 2);
    let reader = replacing(&work, 2, 0, reader);
    let retry = asking::receipt(&asking::reply(&mut work.pair, asking::request("again", &[reader])));
    assert_eq!(retry["tasks"][0]["access"], "files-only", "{retry}");
    assert_eq!(
        work.text(
            "SELECT value FROM meta WHERE key='task_retry:'||?1",
            task["task"].as_str().unwrap()
        ),
        retry["tasks"][0]["task"]
    );
}

#[test]
fn a_refused_return_leaves_the_retry_for_a_fresh_system_copy() {
    for has_role in [true, false] {
        for at in [0, 1] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let copy = as_reviewer(experiment(), has_role);
            let mut work = failed_group(&[reader.clone(), copy.clone()]);
            let child = work.text(
                "SELECT child_thread FROM tasks WHERE system_copy IS NOT NULL AND instance=?1",
                "opencode",
            );
            let returning = as_reviewer(with("opencode", &json!({"continue_child":child})), has_role);
            let mut choices = vec![replacing(&work, 0, 1, copy)];
            choices.insert(at, returning);
            let card = group_card(&mut work, "both", &choices);
            let detail = card["detail"].as_str().unwrap();
            assert_eq!(detail.matches("Won’t start").count(), 1, "{detail}");
            assert!(detail.contains("In a system copy"), "{detail}");
            let given = allow_group(&mut work, &card);
            let refused = &given["tasks"][at];
            assert!(refused["refusal"].as_str().unwrap().contains("start fresh"), "{given}");
            assert!(refused["child"].is_null(), "{given}");
            let fresh = &given["tasks"][1 - at];
            assert_eq!(fresh["system_copy"]["state"], "preparing", "{given}");
            assert_eq!(fresh["access"], "files-only", "{given}");
            assert_ne!(fresh["child"].as_str().unwrap(), child);
            assert_eq!(standing_limits(&work), 1);
            let reader = replacing(&work, 0, 0, reader);
            let call = tool(&work.pair, "main", "delegate", asking::request("reader", &[reader]));
            let again = asking::receipt(&work.pair.response(&call));
            assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
            assert!(again["tasks"][0].get("system_copy").is_none(), "{again}");
        }
    }
}

#[test]
fn a_refused_named_return_can_retry_only_its_chosen_child() {
    check_refused_return(true, "files-only");
}

#[test]
fn a_refused_return_without_a_role_needs_approval_for_the_same_child() {
    check_refused_return(false, "parent");
}

fn check_refused_return(has_role: bool, access: &str) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
    let reviewer = as_reviewer(asking::asks("opencode", access), has_role);
    let first = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","assignments":[reviewer]}),
    );
    let child = first["tasks"][0]["child"].as_str().unwrap();
    let mut returning = reviewer.clone();
    returning["continue_child"] = json!(child);
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"both","assignments":[returning,reviewer]}),
    );
    let refused = &given["tasks"][0];
    assert!(refused["refusal"].as_str().unwrap().contains("busy"), "{given}");
    assert!(refused["child"].is_null(), "{given}");
    let sibling = given["tasks"][1]["child"].as_str().unwrap();
    for id in [child, sibling] {
        work.opens(id, 1, reviewer["model"].as_str().unwrap());
        work.finishes(id, 1);
    }
    refresh_parent(&mut work.pair);
    returning["replaces_task"] = refused["task"].clone();
    let mut wrong = returning.clone();
    wrong["continue_child"] = json!(sibling);
    let reply = asking::reply(&mut work.pair, asking::request("wrong", &[wrong]));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(asking::tasks(&work.pair), 3);
    let (key, given) = if has_role {
        (
            "task_retry:",
            asking::receipt(&asking::reply(&mut work.pair, asking::request("retry", &[returning]))),
        )
    } else {
        let card = group_card(&mut work, "return", &[returning]);
        assert!(card["detail"].as_str().unwrap().contains(child), "{card}");
        ("task_replaced_by:", allow_group(&mut work, &card))
    };
    assert_eq!(given["tasks"][0]["child"], child, "{given}");
    assert_eq!(given["tasks"][0]["access"], access, "{given}");
    assert_eq!(
        work.text(
            &format!("SELECT value FROM meta WHERE key='{key}'||?1"),
            refused["task"].as_str().unwrap()
        ),
        given["tasks"][0]["task"]
    );
}

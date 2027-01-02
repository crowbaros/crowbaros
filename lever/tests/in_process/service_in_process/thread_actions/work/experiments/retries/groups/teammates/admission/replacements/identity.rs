use super::*;

#[test]
fn a_fresh_child_and_a_continuation_retry_their_own_tasks_in_either_order() {
    for from in [0, 1] {
        for at in [0, 1] {
            for extra in [true, false] {
                check_continuation(from, at, extra);
            }
        }
    }
}

fn retry_group(work: &mut Working, mut choices: Vec<Value>, extra: bool) -> Value {
    if extra {
        choices.push(asking::assign("fake"));
        let card = group_card(work, "extra", &choices);
        allow_group(work, &card)
    } else {
        let reply = asking::reply(&mut work.pair, asking::request("retry", &choices));
        asking::receipt(&reply)
    }
}

fn check_continuation(from: usize, at: usize, extra: bool) {
    let writer = asking::asks("opencode", "parent");
    let mut work = failed_group(&[writer.clone(), writer.clone()]);
    let child = work.text(
        &format!("SELECT child_thread FROM tasks WHERE instance=?1 AND position={from}"),
        "opencode",
    );
    let mut choices = vec![replacing(&work, 0, 1 - from, writer)];
    let returning = replacing(&work, 0, from, with("opencode", &json!({"continue_child":child})));
    choices.insert(at, returning);
    let given = retry_group(&mut work, choices, extra);
    assert_eq!(given["tasks"][at]["child"], child);
    assert_ne!(given["tasks"][1 - at]["child"], child);
    for (original, successor) in [(from, at), (1 - from, 1 - at)] {
        let task = work.text(
            &format!(
                "SELECT value FROM meta JOIN tasks ON key='task_retry:'||id WHERE instance=?1 AND position={original}"
            ),
            "opencode",
        );
        assert_eq!(task, given["tasks"][successor]["task"], "{given}");
    }
}

#[test]
fn naming_a_siblings_task_cannot_move_a_continuation_or_consume_either_retry() {
    let writer = asking::asks("opencode", "parent");
    let mut work = failed_group(&[writer.clone(), writer.clone()]);
    let child = work.text(
        "SELECT child_thread FROM tasks WHERE instance=?1 AND position=1",
        "opencode",
    );
    let returning = with("opencode", &json!({"continue_child":child}));
    let wrong = replacing(&work, 0, 0, returning.clone());
    let sibling = replacing(&work, 0, 1, writer.clone());
    let reply = asking::reply(&mut work.pair, asking::request("wrong", &[sibling, wrong]));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(asking::tasks(&work.pair), 2);
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
    let right = replacing(&work, 0, 1, returning);
    let sibling = replacing(&work, 0, 0, writer);
    let given = retry_group(&mut work, vec![sibling, right], false);
    assert_eq!(given["tasks"][1]["child"], child, "{given}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
}

#[test]
fn an_incomplete_message_member_cannot_release_a_retry() {
    for field in ["turn", "member"] {
        let (mut work, choice) = failed_experiment(true);
        let choice = replacing(&work, 0, 0, choice);
        let pair = &mut work.pair;
        assert_eq!(
            pair.db
                .execute(
                    "UPDATE meta SET value=json_remove(value,?1) WHERE key GLOB 'message_member:*' AND value->>'$.turn' IS NOT NULL",
                    [format!("$.{field}")],
                )
                .unwrap(),
            1
        );
        let reply = asking::reply(pair, asking::request("retry", &[choice]));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(asking::tasks(pair), 1);
        assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    }
}

#[test]
fn a_damaged_limit_cannot_widen_a_displaced_readers_access() {
    for (field, value) in [
        ("access", "files-only"),
        ("access", "commands"),
        ("access", "parent"),
        ("kept", "missing"),
    ] {
        let mut work = failed_group(&[asking::asks("opencode", "files-only")]);
        let other = named(asking::asks("opencode", "files-only"), "researcher");
        let missing = replacing(&work, 0, 0, missing_reviewer_for_test(false));
        approve_choices(&mut work, "partial", &[other, missing], Some(1));
        finish_report(&mut work, 2);
        assert_eq!(
            work.pair
                .db
                .execute(
                    "UPDATE meta SET value=json_set(value,?1,?2)
                 WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit'
                  AND value->>'$.access'='files-only' AND value->>'$.kept' IS NOT NULL",
                    (format!("$.{field}"), value),
                )
                .unwrap(),
            1
        );
        let before = asking::tasks(&work.pair);
        let retry = replacing(&work, 0, 0, asking::assign("opencode"));
        let reply = asking::reply(&mut work.pair, asking::request("default", &[retry]));
        if value == "files-only" {
            assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "files-only", "{reply}");
        } else {
            assert_eq!(reply["ok"], false, "{field}={value} {reply}");
            assert_eq!(asking::tasks(&work.pair), before);
        }
    }
}

#[test]
fn a_skipped_replacement_cannot_give_two_tasks_the_same_message_member() {
    let mut work = second_look("files-only");
    let trial = named(experiment(), "reviewer");
    approve_choices(&mut work, "partial", &[trial, asking::assign("fake")], Some(0));
    refresh_parent(&mut work.pair);
    let refused = "tasks WHERE state='refused' AND replaced_turn IS NULL";
    let standing = "tasks t JOIN meta m ON m.key='message_member:'||t.id
        WHERE t.replaced_turn IS NULL AND m.value->>'$.turn'=2 AND m.value->>'$.member'=1";
    assert_eq!(work.pair.count(refused), 1);
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let card = group_card(&mut work, "read", std::slice::from_ref(&reader));
    let before = asking::tasks(&work.pair);
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER skip_replaced BEFORE UPDATE OF replaced_turn ON tasks WHEN OLD.state='refused'
         BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    nothing_admitted(&mut work, before);
    assert_eq!(work.pair.count(refused), 1);
    assert_eq!(work.pair.count(standing), 1);
    work.pair.db.execute_batch("DROP TRIGGER skip_replaced").unwrap();
    let card = group_card(&mut work, "again", &[reader]);
    let given = allow_group(&mut work, &card);
    assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
    assert_eq!(work.pair.count(refused), 0);
    assert_eq!(work.pair.count(standing), 1);
}

fn expect_only_first(work: &mut Working) -> Value {
    let reply = work.pair.next();
    assert_eq!(reply["ok"], true, "{reply}");
    let given = asking::receipt(&reply);
    let tasks = &given["tasks"];
    assert!(tasks[0]["child"].is_string(), "{given}");
    assert!(tasks[1]["refusal"].as_str().unwrap().contains("busy"), "{given}");
    assert!(tasks[1]["child"].is_null(), "{given}");
    given
}

#[test]
fn a_child_busy_during_checks_does_not_block_an_independent_start() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let first = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","assignments":[asking::assign("fake")]}),
    );
    let child = first["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, MODEL);
    work.finishes(child, 1);
    refresh_parent(&mut work.pair);
    begin_check(
        &mut work,
        &[asking::assign("fake"), with("fake", &json!({"continue_child":child}))],
    );
    message_child(&mut work, child);
    expect_only_first(&mut work);
}

#[test]
fn a_child_busy_after_approval_leaves_its_source_in_place() {
    let mut work = failed_group(&[asking::assign("fake")]);
    let child = work.text("SELECT child_thread FROM tasks WHERE instance=?1", "fake");
    let returning = replacing(&work, 0, 0, with("fake", &json!({"continue_child":child})));
    let card = group_card(&mut work, "replace", &[asking::asks("opencode", "parent"), returning]);
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    message_child(&mut work, &child);
    expect_only_first(&mut work);
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
}

#[test]
fn a_child_busy_during_a_group_retry_keeps_its_own_retry() {
    for changed in [false, true] {
        let writer = asking::asks("opencode", "parent");
        let mut work = failed_group(&[writer.clone(), asking::assign("fake")]);
        let child = work.text("SELECT child_thread FROM tasks WHERE instance=?1", "fake");
        let writer = replacing(&work, 0, 0, writer);
        let returning = replacing(&work, 0, 1, with("fake", &json!({"continue_child":child})));
        begin_check(&mut work, &[writer, returning]);
        message_child(&mut work, &child);
        if changed {
            assert_eq!(
                work.pair
                    .db
                    .execute("UPDATE tasks SET limited_to='commands' WHERE child_thread=?1", [&child])
                    .unwrap(),
                1
            );
            nothing_admitted(&mut work, 2);
        } else {
            let given = expect_only_first(&mut work);
            assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
            let linked = work.text(
                "SELECT value FROM meta JOIN tasks ON key='task_retry:'||id WHERE instance=?1",
                "opencode",
            );
            assert_eq!(given["tasks"][0]["task"], linked, "{given}");
            assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
            let retry = replacing(&work, 0, 1, asking::assign("fake"));
            let again = asking::reply(&mut work.pair, asking::request("again", &[retry]));
            let retry = asking::receipt(&again);
            let linked = work.text(
                "SELECT value FROM meta JOIN tasks ON key='task_retry:'||id WHERE child_thread=?1",
                &child,
            );
            assert_eq!(retry["tasks"][0]["task"], linked, "{retry}");
        }
    }
}

#[test]
fn a_fresh_assignment_on_the_same_turn_keeps_the_limit_after_a_replacement() {
    for wider in [false, true] {
        let mut work = failed_group(&[asking::asks("opencode", "files-only")]);
        let writer = asking::asks("opencode", "parent");
        let replacement = replacing(&work, 0, 0, writer.clone());
        let card = group_card(&mut work, "replace", &[replacement]);
        let given = allow_group(&mut work, &card);
        assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
        let choice = if wider { writer } else { asking::assign("opencode") };
        let card = group_card(&mut work, "fresh", &[choice]);
        if wider {
            let detail = card["detail"].as_str().unwrap();
            assert!(detail.contains("more than you chose for it: Files only"), "{detail}");
        } else {
            assert_eq!(
                allow_group(&mut work, &card)["tasks"][0]["access"],
                "files-only",
                "{card}"
            );
        }
    }
}

#[test]
fn a_new_failure_before_or_after_approval_changes_the_choices_on_the_card() {
    for prior in [false, true] {
        for mixed in [false, true] {
            for before_answer in [false, true] {
                let (mut work, child) = working_reader(prior);
                asking::ask_before(&mut work.pair);
                let mut choices = vec![asking::assign("fake")];
                if mixed {
                    choices.insert(0, asking::asks("opencode", "files-only"));
                }
                let card = group_card(&mut work, "candidate", &choices);
                let detail = card["detail"].as_str().unwrap();
                assert_eq!(detail.starts_with("Requested:"), prior, "{detail}");
                if !before_answer {
                    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
                }
                work.pair.selected(HarnessEvent::PromptFinished {
                    thread_id: child,
                    turn: 1,
                    outcome: TurnOutcome::Failed("No result".into()),
                });
                if before_answer {
                    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
                }
                nothing_admitted(&mut work, 1 + i64::from(prior));
                assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
                let next = group_card(&mut work, "fresh", &choices);
                let detail = next["detail"].as_str().unwrap();
                assert!(detail.lines().next().unwrap().contains("opencode"), "{detail}");
                let given = allow_group(&mut work, &next);
                assert!(given["tasks"][0]["child"].is_string(), "{given}");
            }
        }
    }
}

#[test]
fn a_failed_copy_update_keeps_the_continued_childs_retry() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
    std::fs::write(work.pair.project.join("text"), "original").unwrap();
    copies::repository(&work.pair.project);
    let mut writer = asking::asks("opencode", "parent");
    writer["workspace"] = json!({"type":"copy"});
    let sibling = asking::asks("codex", "parent");
    let first = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group",
            "assignments":[writer,sibling]}),
    );
    let task = &first["tasks"][0];
    let child = task["child"].as_str().unwrap();
    fail(&mut work, task, writer["model"].as_str().unwrap());
    fail(&mut work, &first["tasks"][1], sibling["model"].as_str().unwrap());
    finish_report(&mut work, 1);
    let missing = with(
        "opencode",
        &json!({"continue_child":child,"workspace":{"type":"copy","start":{"revision":"0".repeat(40)}}}),
    );
    let missing = replacing(&work, 0, 0, missing);
    let sibling = replacing(&work, 0, 1, sibling);
    let reply = asking::reply(&mut work.pair, asking::request("group", &[missing, sibling]));
    let given = asking::receipt(&reply);
    assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
    assert!(given["tasks"][1]["child"].is_string(), "{given}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
    let again = replacing(&work, 0, 0, with("opencode", &json!({"continue_child":child})));
    let retry = asking::receipt(&asking::reply(&mut work.pair, asking::request("continue", &[again])));
    assert_eq!(retry["tasks"][0]["child"], child, "{retry}");
    assert_eq!(
        work.text(
            "SELECT value FROM meta WHERE key='task_retry:'||?1",
            task["task"].as_str().unwrap()
        ),
        retry["tasks"][0]["task"],
    );
}

#[test]
fn a_fresh_system_copy_on_the_same_turn_still_needs_permission_to_edit() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let mut work = failed_group(&[reader]);
    let writer = replacing(&work, 0, 0, named(asking::asks("opencode", "parent"), "reviewer"));
    let card = group_card(&mut work, "replace", std::slice::from_ref(&writer));
    let given = allow_group(&mut work, &card);
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, writer["model"].as_str().unwrap());
    work.finishes(child, 1);
    let copy = named(experiment(), "reviewer");
    let reply = asking::reply(&mut work.pair, asking::request("same-turn-copy", &[copy]));
    refused(&reply, "permission to edit");
}

#[test]
fn a_fresh_assignment_never_borrows_a_continued_writers_access() {
    for has_role in [true, false] {
        for returning in [0, 1] {
            for state in [Writer::Idle, Writer::BusyBeforeApproval, Writer::BusyDuringChecks] {
                for explicit in [false, true] {
                    check_writer_access(has_role, returning, state, explicit);
                }
            }
        }
    }
}

fn check_writer_access(has_role: bool, returning: usize, state: Writer, explicit: bool) {
    let reviewer = |choice| as_reviewer(choice, has_role);
    let reader = reviewer(asking::asks("opencode", "files-only"));
    let mut work = failed_group_in(&[reader], has_role);
    let writer = replacing(&work, 0, 0, reviewer(asking::asks("opencode", "parent")));
    let model = writer["model"].as_str().unwrap();
    let card = group_card(&mut work, "replace", std::slice::from_ref(&writer));
    let first = allow_group(&mut work, &card);
    let source = &first["tasks"][0];
    let child = source["child"].as_str().unwrap();
    fail(&mut work, source, model);
    let fresh = reviewer(asking::assign("opencode"));
    let mut choices = vec![fresh.clone()];
    let mut continued = reviewer(with("opencode", &json!({"continue_child":child})));
    if explicit {
        continued["access"] = json!("parent");
    }
    choices.insert(returning, replacing(&work, 1, 0, continued));
    if state == Writer::BusyBeforeApproval {
        message_child(&mut work, child);
    }
    let card = group_card(&mut work, "both", &choices);
    let detail = card["detail"].as_str().unwrap();
    assert_eq!(
        detail.matches("Access: Full access").count(),
        usize::from(state != Writer::BusyBeforeApproval),
        "{detail}"
    );
    assert!(!detail.contains("more than you chose"), "{detail}");
    let given = if state == Writer::BusyDuringChecks {
        let release = overlaps::hold_approval(&mut work.pair, TOOL, &card);
        message_child(&mut work, child);
        release(&mut work.pair.service);
        asking::receipt(&work.pair.next())
    } else {
        allow_group(&mut work, &card)
    };
    let other = &given["tasks"][1 - returning];
    assert_eq!(other["access"], "files-only", "{given}");
    let sibling = other["child"].as_str().unwrap();
    assert_ne!(sibling, child);
    let next = &given["tasks"][returning];
    let id = source["task"].as_str().unwrap();
    let link = if has_role { "task_replaced_by:" } else { "task_retry:" };
    let link = work.text(
        &format!("SELECT coalesce((SELECT value FROM meta WHERE key='{link}'||?1),'missing')"),
        id,
    );
    if state == Writer::Idle {
        assert_eq!(next["child"], child, "{given}");
        assert_eq!(next["access"], "parent", "{given}");
        assert_eq!(next["task"], link);
        return;
    }
    assert!(next["refusal"].as_str().unwrap().contains("busy"), "{given}");
    assert_eq!(link, "missing");
    work.opens(sibling, 1, model);
    work.finishes(sibling, 1);
    work.prompt_in(child, 2).unwrap();
    work.finishes(child, 2);
    refresh_parent(&mut work.pair);
    let fresh = replacing(&work, 1, 0, fresh);
    let retry = asking::receipt(&asking::reply(&mut work.pair, asking::request("again", &[fresh])));
    assert_eq!(retry["tasks"][0]["access"], "parent", "{retry}");
    assert_eq!(
        retry["tasks"][0]["task"],
        work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", id)
    );
}

#[test]
fn a_refused_reader_keeps_only_the_grant_that_was_reviewed() {
    for sibling in [false, true] {
        for change in [None, Some(false), Some(true)] {
            let reader = asking::asks("opencode", "files-only");
            let mut work = if sibling {
                failed_group(&[asking::asks("opencode", "parent"), reader])
            } else {
                failed_group(&[reader])
            };
            let before = asking::tasks(&work.pair);
            let missing = replacing(&work, 0, usize::from(sibling), missing_reviewer_for_test(false));
            let card = group_card(&mut work, "partial", &[asking::assign("fake"), missing]);
            assert!(card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
            let alter = |work: &Working| {
                let update = if sibling {
                    "UPDATE tasks SET limited_to='commands' WHERE state='failed' AND limited_to='parent'"
                } else {
                    "UPDATE tasks SET effort='low' WHERE state='failed' AND effort='high'"
                };
                assert_eq!(work.pair.db.execute(update, []).unwrap(), 1);
            };
            if change == Some(false) {
                alter(&work);
            }
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
            if change == Some(true) {
                alter(&work);
            }
            let held = "meta WHERE key GLOB 'message_member:*' AND value->>'$.kept' IS NOT NULL";
            if change.is_some() {
                nothing_admitted(&mut work, before);
                assert_eq!(work.pair.count(held), 0);
                assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
                let fresh = group_card(&mut work, "fresh", &[asking::assign("fake")]);
                assert!(fresh["detail"].as_str().unwrap().contains("Requested:"), "{fresh}");
                let retry = allow_group(&mut work, &fresh);
                assert!(retry["tasks"][0]["child"].is_string(), "{retry}");
            } else {
                let given = asking::receipt(&work.pair.next());
                assert!(given["tasks"][0]["child"].is_string(), "{given}");
                assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
                assert_eq!(work.pair.count(held), 1);
            }
        }
    }
}

#[test]
fn a_busy_extra_child_beside_a_retry_does_not_gain_a_retry() {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let writer = asking::asks("opencode", "parent");
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group",
            "assignments":[writer, asking::assign("fake")]}),
    );
    fail(&mut work, &given["tasks"][0], writer["model"].as_str().unwrap());
    let child = given["tasks"][1]["child"].as_str().unwrap();
    work.opens(child, 1, MODEL);
    work.finishes(child, 1);
    finish_report(&mut work, 1);
    let extra = with("fake", &json!({"continue_child":child}));
    let writer = replacing(&work, 0, 0, writer);
    let card = group_card(&mut work, "replace", &[writer, extra]);
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    message_child(&mut work, child);
    let replacement = expect_only_first(&mut work);
    assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
    assert_eq!(
        work.text(
            "SELECT value FROM meta WHERE key='task_retry:'||?1",
            given["tasks"][0]["task"].as_str().unwrap()
        ),
        replacement["tasks"][0]["task"]
    );
}

#[test]
fn a_failed_copy_leaves_the_chosen_message_member_available() {
    for at in [0, 1] {
        let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        send_team(&mut work, "parent");
        refresh_parent(&mut work.pair);
        let reviewer = named(asking::asks("opencode", "parent"), "reviewer");
        let mut copy = reviewer.clone();
        copy["workspace"] = json!({"type":"copy","compare_with":"0".repeat(40)});
        let mut choices = vec![named(asking::asks("opencode", "files-only"), "researcher")];
        choices.insert(at, copy);
        let card = group_card(&mut work, "both", &choices);
        assert!(!card["detail"].as_str().unwrap().contains("Won’t start"), "{card}");
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][1 - at]["child"].is_string(), "{given}");
        assert!(given["tasks"][at]["refusal"].is_string(), "{given}");
        let claims = "tasks t JOIN meta m ON m.key='message_member:'||t.id
            WHERE m.value->>'$.turn'=2 AND m.value->>'$.member'=1 AND m.value->>'$.claim'='chosen'";
        let refused = format!(
            "{claims} AND t.state='refused' AND m.value->>'$.refused'
            AND m.value->>'$.saved.members[0].role'='reviewer' AND m.value->>'$.access'='parent'"
        );
        assert_eq!(work.pair.count(&refused), 1);
        let again = group_card(&mut work, "retry", &[reviewer]);
        let retry = allow_group(&mut work, &again);
        assert!(retry["tasks"][0]["child"].is_string(), "{retry}");
        assert_eq!(work.pair.count(&format!("{refused} AND t.replaced_turn=2")), 1);
        assert_eq!(
            work.pair.count(&format!(
                "{claims} AND t.replaced_turn IS NULL AND NOT (m.value->>'$.refused') AND t.child_thread IS NOT NULL"
            )),
            1
        );
    }
}

#[test]
fn a_child_already_busy_keeps_its_retry_beside_a_fresh_writer() {
    for from in [0, 1] {
        for at in [0, 1] {
            check_busy_continuation(from, at, false);
        }
    }
}

#[test]
fn a_child_already_busy_keeps_its_source_beside_a_retry_and_new_work() {
    for from in [0, 1] {
        for at in [0, 1] {
            check_busy_continuation(from, at, true);
        }
    }
}

fn check_busy_continuation(from: usize, at: usize, extra: bool) {
    let writer = asking::asks("opencode", "parent");
    let mut work = failed_group(&[writer.clone(), writer.clone()]);
    let child = work.text(
        &format!("SELECT child_thread FROM tasks WHERE instance=?1 AND position={from}"),
        "opencode",
    );
    message_child(&mut work, &child);
    let returning = replacing(&work, 0, from, with("opencode", &json!({"continue_child":child})));
    let mut choices = vec![replacing(&work, 0, 1 - from, writer)];
    choices.insert(at, returning.clone());
    let given = retry_group(&mut work, choices, extra);
    assert!(
        given["tasks"][at]["refusal"].as_str().unwrap().contains("busy"),
        "{given}"
    );
    assert!(given["tasks"][1 - at]["child"].is_string(), "{given}");
    let sibling = work.text(
        &format!("SELECT value FROM meta JOIN tasks ON key='task_retry:'||id WHERE instance=?1 AND position={} AND state='failed'", 1-from),
        "opencode",
    );
    assert_eq!(sibling, given["tasks"][1 - at]["task"], "{given}");
    assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
    work.prompt_in(&child, 2).unwrap();
    work.finishes(&child, 2);
    let later = asking::receipt(&asking::reply(&mut work.pair, asking::request("later", &[returning])));
    assert_eq!(later["tasks"][0]["child"], child, "{later}");
    let taken = work.text(
        "SELECT value FROM meta JOIN tasks ON key='task_retry:'||id WHERE child_thread=?1 AND state='failed'",
        &child,
    );
    assert_eq!(taken, later["tasks"][0]["task"], "{later}");
}

fn failed_reviewer_return(twin: Option<&str>) -> (Working, Value, String) {
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let mut work = failed_group_in(std::slice::from_ref(&writer), true);
    let child = work.text("SELECT child_thread FROM tasks WHERE instance=?1", "opencode");
    let returning = with("opencode", &json!({"role":"reviewer","continue_child":child}));
    let mut choices = vec![replacing(&work, 0, 0, returning.clone())];
    if let Some(access) = twin {
        choices.push(named(asking::asks("opencode", access), "reviewer"));
    }
    let card = group_card(&mut work, "explicit", &choices);
    let given = allow_group(&mut work, &card);
    let task = &given["tasks"][0];
    assert_eq!(task["child"], child, "{given}");
    assert_eq!(task["mode"], FULL, "{given}");
    work.prompt_in(&child, 2).unwrap();
    work.pair.selected(HarnessEvent::PromptFinished {
        thread_id: child.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed("No result".into()),
    });
    until(&mut work, "the return to fail", |work| work.task_of(&child) == "failed");
    if twin.is_some() {
        fail(&mut work, &given["tasks"][1], writer["model"].as_str().unwrap());
    }
    finish_report(&mut work, 2);
    let returning = replacing(&work, 1, 0, returning);
    (work, returning, task["task"].as_str().unwrap().to_owned())
}

#[test]
fn a_busy_reviewer_keeps_its_return_when_a_fresh_reviewer_starts() {
    for at in [0, 1] {
        for (twin, early) in [(false, true), (false, false), (true, true)] {
            check_reviewer_return(at, twin, early);
        }
    }
}

fn check_reviewer_return(at: usize, twin: bool, early: bool) {
    let (mut work, returning, source) = failed_reviewer_return(twin.then_some("parent"));
    let child = returning["continue_child"].as_str().unwrap();
    let reviewer = named(asking::asks("opencode", "parent"), "reviewer");
    let mut choices = vec![if twin {
        replacing(&work, 1, 1, reviewer)
    } else {
        reviewer
    }];
    choices.insert(at, returning.clone());
    if early {
        message_child(&mut work, child);
    }
    let given = if twin {
        let call = tool(&work.pair, "main", "delegate", asking::request("twins", &choices));
        asking::receipt(&work.pair.response(&call))
    } else {
        let card = group_card(&mut work, "extra", &choices);
        if early {
            allow_group(&mut work, &card)
        } else {
            let release = overlaps::hold_approval(&mut work.pair, TOOL, &card);
            message_child(&mut work, child);
            release(&mut work.pair.service);
            asking::receipt(&work.pair.next())
        }
    };
    assert!(
        given["tasks"][at]["refusal"].as_str().unwrap().contains("busy"),
        "{given}"
    );
    let fresh = given["tasks"][1 - at]["child"].as_str().unwrap();
    assert_ne!(fresh, child);
    assert_eq!(
        work.text(
            "SELECT CASE WHEN replaced_turn IS NULL AND NOT EXISTS
            (SELECT 1 FROM meta WHERE key IN ('task_retry:'||?1,'task_replaced_by:'||?1))
            THEN 'available' ELSE 'taken' END FROM tasks WHERE id=?1",
            &source
        ),
        "available",
        "{given}"
    );
    work.prompt_in(child, 3).unwrap();
    work.finishes(child, 3);
    work.opens(fresh, 1, returning["model"].as_str().unwrap());
    work.finishes(fresh, 1);
    refresh_parent(&mut work.pair);
    let later = tool(
        &work.pair,
        "main",
        "delegate",
        asking::request("later", std::slice::from_ref(&returning)),
    );
    let retry = asking::receipt(&work.pair.response(&later));
    assert_eq!(retry["tasks"][0]["child"], child, "{retry}");
    assert_eq!(retry["tasks"][0]["mode"], FULL, "{retry}");
    assert_eq!(
        work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", &source),
        retry["tasks"][0]["task"]
    );
}

#[test]
fn a_returning_reviewers_actual_mode_still_needs_to_match() {
    let (mut work, returning, _) = failed_reviewer_return(None);
    let mode = work.choose_mode(returning["continue_child"].as_str().unwrap(), "plan");
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    let card = group_card(&mut work, "changed", &[returning]);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("Full access") && detail.contains("Plan"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
}

#[test]
fn a_return_wider_than_a_siblings_limit_replaces_only_the_approved_task() {
    let (mut work, returning, source) = failed_reviewer_return(Some("files-only"));
    let card = group_card(&mut work, "wider", std::slice::from_ref(&returning));
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("more than you chose for it: Files only"), "{detail}");
    let given = allow_group(&mut work, &card);
    let task = &given["tasks"][0];
    assert_eq!(task["child"], returning["continue_child"], "{given}");
    assert_eq!(task["mode"], FULL, "{given}");
    assert_eq!(
        work.text("SELECT value FROM meta WHERE key='task_replaced_by:'||?1", &source),
        task["task"]
    );
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    assert_eq!(work.pair.count("tasks WHERE position=1 AND replaced_turn IS NULL"), 1);
}

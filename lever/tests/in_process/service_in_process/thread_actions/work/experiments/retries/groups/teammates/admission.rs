use super::*;

mod replacements;

fn hold_ending(work: &mut Working) {
    let thread = work.pair.target.clone();
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER hold_ending BEFORE UPDATE OF state ON turns WHEN NEW.state != 'working'
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    work.pair.selected(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    assert_eq!(work.turn_state(&thread, 1), "working");
}

fn save_ending(work: &mut Working) {
    work.pair.db.execute_batch("DROP TRIGGER hold_ending").unwrap();
    work.pair.service.on_wake(&mut work.pair.log);
    assert_eq!(work.turn_state(&work.pair.target, 1), "done");
}

fn begin_check(work: &mut Working, choices: &[Value]) {
    let call = tool(&work.pair, "main", "delegate", asking::request("candidate", choices));
    let pair = &mut work.pair;
    let outcome = pair
        .service
        .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(outcome.reply.is_none());
    assert!(
        !outcome
            .broadcasts
            .iter()
            .any(|event| event.message["event"] == "request")
    );
}

fn nothing_admitted(work: &mut Working, before: i64) {
    let reply = work.pair.next();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(asking::tasks(&work.pair), before, "{reply}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
}

#[test]
fn a_pending_ending_requires_consent_even_for_the_current_choice() {
    for exact in [false, true] {
        let mut work = parent_on(HarnessKind::OpenCode, FULL);
        let reader = asking::asks("opencode", "files-only");
        if exact {
            choose(&work.pair, &reader["model"], "files-only");
        }
        hold_ending(&mut work);
        let card = group_card(&mut work, "read", &[reader]);
        assert!(card["detail"].as_str().unwrap().contains("Files only"), "{card}");
        assert_eq!(asking::tasks(&work.pair), 0);
    }
}

#[test]
fn a_pending_ending_during_checks_cannot_start_work_or_consume_retries() {
    let choices = [asking::asks("opencode", "files-only"), experiment()];
    for count in 0..=2 {
        let mut work = if count == 0 {
            parent_on(HarnessKind::OpenCode, FULL)
        } else {
            failed_group(&choices)
        };
        let before = asking::tasks(&work.pair);
        let requests = if count == 0 {
            vec![choices[0].clone()]
        } else {
            choices[..count]
                .iter()
                .enumerate()
                .map(|(index, choice)| replacing(&work, 0, index, choice.clone()))
                .collect()
        };
        begin_check(&mut work, &requests);
        hold_ending(&mut work);
        nothing_admitted(&mut work, before);
    }
}

#[test]
fn a_retry_or_replacement_requires_the_original_task_to_stand_at_admission() {
    for replace in [false, true] {
        let choices = [asking::asks("opencode", "files-only")];
        let mut work = failed_group(&choices);
        if replace {
            let replacement = replacing(&work, 0, 0, asking::assign("fake"));
            let card = group_card(&mut work, "replacement", &[replacement]);
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
        } else {
            let retry = replacing(&work, 0, 0, choices[0].clone());
            begin_check(&mut work, &[retry]);
        }
        let changed = work
            .pair
            .db
            .execute("UPDATE tasks SET state='done' WHERE state='failed'", [])
            .unwrap();
        assert_eq!(changed, 1);
        nothing_admitted(&mut work, 1);
    }
}

#[test]
fn an_unchanged_access_label_cannot_cover_a_different_grant() {
    for during_checks in [false, true] {
        let reader = asking::asks("opencode", "files-only");
        let writer = asking::asks("opencode", "parent");
        let mut work = failed_group(&[reader, writer.clone()]);
        let assignments = [replacing(&work, 0, 0, writer.clone()), replacing(&work, 0, 1, writer)];
        let card = group_card(&mut work, "replace", &assignments);
        if during_checks {
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
        }
        assert_eq!(
            work.pair
                .db
                .execute(
                    "UPDATE tasks SET limited_to='commands' WHERE state='failed' AND limited_to='parent'",
                    [],
                )
                .unwrap(),
            1
        );
        if !during_checks {
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
        }
        nothing_admitted(&mut work, 2);
        assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
    }
}

fn working_reader(prior_failure: bool) -> (Working, String) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let choice = asking::asks("opencode", "files-only");
    let sibling = asking::asks("codex", "parent");
    let mut choices = vec![choice.clone()];
    if prior_failure {
        choices.push(sibling.clone());
    }
    let first = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group","assignments":choices}),
    );
    if prior_failure {
        fail(&mut work, &first["tasks"][1], sibling["model"].as_str().unwrap());
    }
    let task = &first["tasks"][0];
    let child = task["child"].as_str().unwrap();
    open_on(
        &mut work,
        child,
        "first",
        task["mode"].as_str().unwrap(),
        choice["model"].as_str().unwrap(),
    );
    work.prompt_in(child, 1).unwrap();
    refresh_parent(&mut work.pair);
    (work, child.to_string())
}

fn fail_reader(work: &mut Working, child: String, block: bool) {
    if block {
        work.pair
            .db
            .execute_batch(
                "CREATE TRIGGER hold_failure BEFORE UPDATE OF state ON turns WHEN NEW.state='failed'
             BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
    }
    work.pair.selected(HarnessEvent::PromptFinished {
        thread_id: child,
        turn: 1,
        outcome: TurnOutcome::Failed("No result".into()),
    });
    nothing_admitted(work, 1);
}

#[test]
fn a_persons_assignment_failing_during_checks_requires_a_new_decision() {
    for proposed in [asking::asks("opencode", "parent"), asking::assign("fake")] {
        for block in [false, true] {
            let (mut work, child) = working_reader(false);
            begin_check(&mut work, std::slice::from_ref(&proposed));
            fail_reader(&mut work, child, block);
        }
    }
}

#[test]
fn approval_cannot_cover_a_new_retry_or_a_new_ending_while_the_work_is_checked() {
    for access in ["files-only", "parent"] {
        for (block, pending) in [(false, false), (true, false), (true, true)] {
            let (mut work, child) = working_reader(false);
            asking::ask_before(&mut work.pair);
            if pending {
                hold_ending(&mut work);
            }
            let card = group_card(&mut work, "candidate", &[asking::asks("opencode", access)]);
            assert!(
                !card["detail"].as_str().unwrap().contains("more than you chose"),
                "{card}"
            );
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
            fail_reader(&mut work, child, block);
        }
    }
}

#[test]
fn a_pending_ending_keeps_the_choice_and_consumes_only_the_approved_retry() {
    for copy in [false, true] {
        let mut work = failed_reviewers(false);
        hold_ending(&mut work);
        check_reviewer_limit(&mut work);
        let assignment = if copy {
            experiment()
        } else {
            asking::asks("opencode", "files-only")
        };
        let choice = named(assignment, "reviewer");
        let retry = replacing(&work, 0, usize::from(copy), choice.clone());
        let card = group_card(&mut work, "retry", &[retry]);
        let given = allow_group(&mut work, &card);
        let task = &given["tasks"][0];
        assert_eq!(task.get("system_copy").is_some(), copy, "{given}");
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
        save_ending(&mut work);
        if copy {
            let again = asking::reply(&mut work.pair, asking::request("again", &[choice]));
            refused(&again, "permission to edit");
        } else {
            let again = group_card(&mut work, "again", &[choice]);
            assert!(again["detail"].as_str().unwrap().starts_with("Requested:"), "{again}");
        }
        assert_eq!(asking::tasks(&work.pair), 3);
    }
}

#[test]
fn an_unsaved_ending_cannot_turn_a_refused_member_into_a_choice() {
    for flush_first in [false, true] {
        let mut work = failed_group(&[asking::assign("fake")]);
        hold_ending(&mut work);
        let reader = asking::asks("opencode", "files-only");
        let unavailable = named(
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
            "reviewer",
        );
        let dependent = named(
            with("opencode", &json!({"access":"files-only","after":[2]})),
            "researcher",
        );
        let replacement = replacing(&work, 0, 0, reader.clone());
        let card = group_card(&mut work, "partial", &[replacement, unavailable, dependent]);
        let detail = card["detail"].as_str().unwrap();
        assert!(detail.contains("Won’t start"), "{card}");
        if flush_first {
            save_ending(&mut work);
        }
        let given = allow_group(&mut work, &card);
        for index in [1, 2] {
            assert!(given["tasks"][index]["refusal"].is_string(), "{given}");
        }
        assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
        assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 1);
        assert!(detail.starts_with("Requested:"), "{card}");
        if !flush_first {
            save_ending(&mut work);
        }
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
        let again = group_card(&mut work, "again", &[named(reader, "researcher")]);
        assert!(again["detail"].as_str().unwrap().starts_with("Requested:"), "{again}");
    }
}

#[test]
fn an_unstartable_member_cannot_claim_a_retry_during_a_group_proposal() {
    let reader = asking::asks("opencode", "files-only");
    let researcher = named(reader.clone(), "researcher");
    let reviewer = named(reader, "reviewer");
    let unavailable = named(with("opencode", &json!({"workspace":{"type":"copy"}})), "reviewer");
    for start in [0, 1] {
        let mut work = failed_group(&[researcher.clone(), reviewer.clone()]);
        let mut choices = [
            replacing(&work, 0, 0, researcher.clone()),
            replacing(&work, 0, 1, unavailable.clone()),
        ];
        choices.swap(0, start);
        let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("partial", &choices)));
        assert!(given["tasks"][start]["child"].is_string(), "{given}");
        assert!(given["tasks"][1 - start]["refusal"].is_string(), "{given}");
        assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
        let retry = replacing(&work, 0, 1, reviewer.clone());
        let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("review", &[retry])));
        assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
        let repeated = group_card(&mut work, "again", std::slice::from_ref(&reviewer));
        assert!(
            repeated["detail"].as_str().unwrap().starts_with("Requested:"),
            "{repeated}"
        );
    }
}

#[test]
fn moving_a_retry_to_a_system_copy_only_consumes_a_matching_experiment() {
    for role in [false, true] {
        for both in [false, true] {
            let assignment = |value| if role { named(value, "reviewer") } else { value };
            let ordinary = assignment(asking::asks("opencode", "parent"));
            let copy = assignment(experiment());
            let mut work = failed_group(&[ordinary.clone(), copy.clone()][..if both { 2 } else { 1 }]);
            asking::ask_before(&mut work.pair);
            let proposed = if both {
                replacing(&work, 0, 1, ordinary.clone())
            } else {
                ordinary.clone()
            };
            let card = replacement(&mut work, proposed);
            assert_eq!(work.pair.answer(&card, "in-system-copy")["reply"], "ok");
            let given = asking::receipt(&work.pair.next());
            assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
            assert_eq!(
                work.pair
                    .count("tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE t.system_copy IS NULL"),
                0
            );
            assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), i64::from(both));
            let policy = json!({"op":"set-delegation","expected":{"when":"ask-before-delegating"},"delegation":{}});
            assert_eq!(by_person(&mut work.pair, &policy)["reply"], "ok");
            let retry = replacing(&work, 0, 0, ordinary);
            let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("ordinary", &[retry])));
            assert!(again["tasks"][0].get("system_copy").is_none(), "{again}");
            let repeated = group_card(&mut work, "copy", &[copy]);
            assert!(
                repeated["detail"].as_str().unwrap().starts_with("Requested:"),
                "{repeated}"
            );
        }
    }
}

fn rejects_damaged_choice(work: &mut Working) {
    let before = asking::tasks(&work.pair);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let reply = asking::reply(&mut work.pair, asking::request("write", &[writer]));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(
        reply["text"],
        "Lever could not read or save this request. Try again later."
    );
    assert_eq!(asking::tasks(&work.pair), before);
}

#[test]
fn a_damaged_personal_choice_cannot_authorize_work() {
    for (path, value) in [
        ("$.saved.members", json!([])),
        ("$.saved.members[0].target.model", json!("other")),
        ("$.saved.members[0].role", json!("")),
    ] {
        let mut work = parent_on(HarnessKind::OpenCode, FULL);
        choose_members(&work, &["reviewer"], "files-only");
        let changed = work
            .pair
            .db
            .execute(
                "UPDATE turns SET delegate=json_set(delegate,?1,json(?2)) WHERE thread_id=?3 AND turn_number=1",
                [path, &value.to_string(), &work.parent],
            )
            .unwrap();
        assert_eq!(changed, 1);
        rejects_damaged_choice(&mut work);
    }
}

#[test]
fn a_damaged_limit_cannot_override_the_saved_access_for_a_refused_member() {
    let mut work = failed_reviewers(false);
    let reader = asking::asks("opencode", "files-only");
    let refused = replacing(&work, 0, 0, refused_trials()[1].clone());
    approve_choices(&mut work, "partial", &[reader, refused], Some(1));
    finish_report(&mut work, 2);
    let other = replacing(&work, 0, 1, asking::assign("fake"));
    approve_choices(&mut work, "other", &[other], None);
    finish_report(&mut work, 3);
    let changed = work
        .pair
        .db
        .execute(
            "UPDATE meta SET value=json_set(value,'$.saved.members[0].access','parent')
          WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit'",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    rejects_damaged_choice(&mut work);
}

fn begin_other(pair: &mut Pair, assignment: Value) -> u64 {
    let peer = TOOL + 1;
    let call = tool(pair, "main", "delegate", asking::request("other", &[assignment]));
    let outcome = pair
        .service
        .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
    let event = outcome
        .broadcasts
        .into_iter()
        .find(|e| e.message["event"] == "request")
        .unwrap();
    assert_eq!(pair.answer(&event.message, "once")["reply"], "ok");
    peer
}

fn approve_other(work: &mut Working, assignment: Value) {
    let pair = &mut work.pair;
    let peer = begin_other(pair, assignment);
    asking::receipt(&project_reply(&mut pair.service, &mut pair.log, peer));
}

#[test]
fn a_refused_duplicate_leaves_the_approved_reader_its_choice_while_a_copy_is_preparing() {
    let reader = asking::asks("opencode", "files-only");
    for reader in [reader.clone(), named(reader, "reviewer")] {
        for refused in [0, 1] {
            let mut work = failed_group_in(&[reader.clone(), reader.clone()], true);
            let pair = &mut work.pair;
            std::fs::write(pair.project.join("text"), "original").unwrap();
            copies::repository(&pair.project);
            pair.service.hold_copies_for_test(true);
            let peer = begin_other(pair, copies::copying(&json!({})));
            assert!(pair.until("the copy begins", |p| !p.copies().is_empty()).is_empty());

            let mut assignments = [
                replacing(&work, 0, 0, reader.clone()),
                replacing(&work, 0, 1, reader.clone()),
            ];
            assignments[refused]["files"] = json!(["text"]);
            assignments[refused].as_object_mut().unwrap().remove("access");
            let mut request = asking::request("partial", &assignments);
            request["report"] = json!("group");
            let reply = asking::reply(&mut work.pair, request);
            let replaced = work.pair.count("tasks WHERE replaced_turn IS NOT NULL");
            let retries = work.pair.count("meta WHERE key GLOB 'task_retry:*'");
            work.pair.service.hold_copies_for_test(false);
            asking::receipt(&project_reply(&mut work.pair.service, &mut work.pair.log, peer));
            let given = asking::receipt(&reply);
            assert!(
                given["tasks"][refused]["refusal"]
                    .as_str()
                    .unwrap()
                    .contains("could only read"),
                "{given}"
            );
            assert_eq!(given["tasks"][1 - refused]["access"], "files-only", "{given}");
            assert!(given["tasks"][1 - refused]["child"].is_string(), "{given}");
            assert_eq!((replaced, retries), (0, 1));
            let source = &assignments[1 - refused]["replaces_task"];
            assert_eq!(
                work.text(
                    "SELECT value FROM meta WHERE key='task_retry:'||?1",
                    source.as_str().unwrap()
                ),
                given["tasks"][1 - refused]["task"]
            );
        }
    }
}

fn overlapping_replacement() -> (Working, u64) {
    let mut work = failed_group_in(&[asking::assign("fake"), asking::asks("opencode", "files-only")], true);
    let copy = copies::copying(&json!({}));
    let retry = replacing(&work, 0, 0, copy.clone());
    let replacement = replacing(&work, 0, 1, copy);
    let pair = &mut work.pair;
    std::fs::write(pair.project.join("text"), "original").unwrap();
    copies::repository(&pair.project);
    pair.service.hold_copies_for_test(true);
    pair.begins(asking::request("retry", std::slice::from_ref(&retry)));
    assert!(pair.until("the retry begins", |p| !p.copies().is_empty()).is_empty());
    let call = tool(pair, "main", "delegate", asking::request("busy", &[retry]));
    let busy = pair
        .service
        .handle_request_from(TOOL + 2, false, true, Some(pair.peer), &call, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(busy["ok"], false, "{busy}");
    assert_eq!(asking::tasks(pair), 2);
    assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    let peer = begin_other(pair, replacement);
    assert!(
        pair.until("the replacement begins", |p| p.copies().len() == 2)
            .is_empty()
    );
    pair.service.hold_copies_for_test(false);
    (work, peer)
}

fn both_started(pair: &Pair, peer: u64, replies: &[crowbar_lever::service::PeerReply]) {
    assert_eq!(replies.len(), 2);
    assert_eq!((replies[0].peer_id, replies[1].peer_id), (TOOL, peer));
    for (reply, key) in replies.iter().zip(["retry", "other"]) {
        let given = asking::receipt(&reply.message);
        assert_eq!(given["key"], key, "{given}");
        let task = &given["tasks"][0];
        assert!(task["copy"]["copy_id"].is_string(), "{given}");
        assert!(task["child"].is_string(), "{given}");
        assert_eq!(task["access"], "parent", "{given}");
        assert_eq!(task["mode"], FULL, "{given}");
    }
    assert_eq!(asking::tasks(pair), 4);
    assert_eq!(
        pair.count("tasks WHERE replaced_turn IS NOT NULL AND instance='opencode'"),
        1
    );
    assert_eq!(
        pair.count(
            "tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE t.instance='fake' AND t.replaced_turn IS NULL"
        ),
        1
    );
}

#[test]
fn a_busy_retry_leaves_a_siblings_replacement_available() {
    let (mut work, peer) = overlapping_replacement();
    let pair = &mut work.pair;
    let replies = catalog::project_replies(&mut pair.service, &mut pair.log, 2);
    both_started(pair, peer, &replies);
}

fn finish_together(pair: &mut Pair, peers: [u64; 2]) {
    let deadline = Instant::now() + LIMIT;
    let mut checks = [None, None];
    while checks.iter().any(Option::is_none) {
        assert!(
            Instant::now() < deadline,
            "both assignments reach the final folder check"
        );
        let wake = pair.service.on_wake(&mut pair.log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
        for (check, peer) in checks.iter_mut().zip(peers) {
            if check.is_none() {
                *check = pair.service.hold_assignment_for_test(peer, true);
            }
        }
    }
    for release in checks {
        release.unwrap()(&mut pair.service);
        crate::service_in_process::copies::wait_for_copy_step(&pair.service);
    }
}

#[test]
fn a_retry_and_its_siblings_replacement_can_finish_both_folder_checks_in_one_wake() {
    for replacement_first in [false, true] {
        let (mut work, peer) = overlapping_replacement();
        let pair = &mut work.pair;
        finish_together(pair, if replacement_first { [peer, TOOL] } else { [TOOL, peer] });
        let mut replies = pair.service.on_wake(&mut pair.log).replies;
        replies.sort_by_key(|reply| reply.peer_id);
        both_started(pair, peer, &replies);
    }
}

#[test]
fn an_open_card_cannot_offer_a_retry_that_another_assignment_has_replaced() {
    let reader = asking::asks("opencode", "files-only");
    let mut work = failed_group(std::slice::from_ref(&reader));
    asking::ask_before(&mut work.pair);
    let retry = replacing(&work, 0, 0, reader);
    let card = group_card(&mut work, "retry", &[retry]);
    let replacement = replacing(&work, 0, 0, asking::assign("fake"));
    approve_other(&mut work, replacement);
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 1);
    assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
    nothing_admitted(&mut work, 2);
}

fn hold_system_copy_retry(ordinary: Value, system: Value) -> Working {
    let mut work = failed_group_in(&[ordinary, system.clone(), asking::assign("fake")], true);
    let system = replacing(&work, 0, 1, system);
    let copy = replacing(&work, 0, 2, copies::copying(&json!({})));
    let pair = &mut work.pair;
    std::fs::write(pair.project.join("text"), "original").unwrap();
    copies::repository(&pair.project);
    pair.service.hold_copies_for_test(true);
    let request = asking::request("in-flight", &[system, copy]);
    let call = tool(pair, "main", "delegate", request);
    let outcome = pair
        .service
        .handle_request_from(TOOL + 1, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    assert!(pair.until("the copy begins", |p| !p.copies().is_empty()).is_empty());
    work
}

fn finish_system_copy_retry(pair: &mut Pair) {
    pair.service.hold_copies_for_test(false);
    let given = asking::receipt(&project_reply(&mut pair.service, &mut pair.log, TOOL + 1));
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
    assert_eq!(pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
}

fn no_system_copy(card: &Value) {
    assert!(
        card["answers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["answer"] != "in-system-copy"),
        "{card}"
    );
}

#[test]
fn a_pending_system_copy_retry_cannot_raise_another_reviewers_access() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let mut work = hold_system_copy_retry(reader, named(experiment(), "reviewer"));
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let card = replacement(&mut work, writer);
    no_system_copy(&card);
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    finish_system_copy_retry(&mut work.pair);
    check_reviewer_limit(&mut work);
}

#[test]
fn a_pending_system_copy_retry_cannot_authorize_a_second_experiment() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let system = named(experiment(), "reviewer");
    let mut work = hold_system_copy_retry(reader, system.clone());
    let retry = asking::reply(&mut work.pair, asking::request("again", &[system]));
    refused(&retry, "permission to edit");
    finish_system_copy_retry(&mut work.pair);
    check_reviewer_limit(&mut work);
}

#[test]
fn an_ordinary_retry_card_cannot_consume_a_pending_system_copy_retry() {
    for moved in [false, true] {
        let ordinary = asking::asks("opencode", "parent");
        let mut work = hold_system_copy_retry(ordinary.clone(), experiment());
        asking::ask_before(&mut work.pair);
        let retry = replacing(&work, 0, 0, ordinary);
        let pending = replacing(&work, 0, 1, experiment());
        let source = pending["replaces_task"].as_str().unwrap();
        let card = group_card(&mut work, "ordinary", &[retry]);
        let answer = if moved { "in-system-copy" } else { "once" };
        assert_eq!(work.pair.answer(&card, answer)["reply"], "ok");
        let given = asking::receipt(&work.pair.next());
        assert_eq!(given["tasks"][0].get("system_copy").is_some(), moved, "{given}");
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), i64::from(!moved));
        assert_eq!(
            work.pair.count("tasks WHERE replaced_turn IS NOT NULL"),
            i64::from(moved)
        );
        let policy = json!({"op":"set-delegation","expected":{"when":"ask-before-delegating"},"delegation":{}});
        assert_eq!(by_person(&mut work.pair, &policy)["reply"], "ok");
        let link = "SELECT value FROM meta WHERE key='task_retry:'||?1";
        work.pair.service.hold_copies_for_test(false);
        let held = asking::receipt(&project_reply(&mut work.pair.service, &mut work.pair.log, TOOL + 1));
        assert!(held["tasks"][0]["system_copy"].is_object(), "{held}");
        assert_eq!(work.text(link, source), held["tasks"][0]["task"]);
        assert_eq!(
            work.pair.count("meta WHERE key GLOB 'task_retry:*'"),
            2 + i64::from(!moved)
        );
    }
}

#[test]
fn a_system_copy_retry_beside_new_work_keeps_the_ordinary_reviewers_limit() {
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    for (instance, extra) in [
        ("opencode", asking::assign("fake")),
        ("opencode", named(asking::asks("opencode", "files-only"), "researcher")),
        ("opencode", asking::asks("opencode", "files-only")),
        ("codex", asking::assign("fake")),
    ] {
        let system = named(
            with(instance, &json!({"access":"parent","workspace":{"type":"system_copy"}})),
            "reviewer",
        );
        let mut work = failed_group(&[reader.clone(), system.clone()]);
        let assignments = [replacing(&work, 0, 1, system), extra];
        let card = group_card(&mut work, "again", &assignments);
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
        let sibling = given["tasks"][1]["child"].as_str().unwrap();
        work.opens(sibling, 1, assignments[1]["model"].as_str().unwrap());
        work.finishes(sibling, 1);
        finish_experiment(&mut work, &given["tasks"][0], &assignments[0]);
        finish_report(&mut work, 2);
        check_reviewer_limit(&mut work);
        assert_eq!(
            work.pair
                .count("tasks WHERE limited_to='files-only' AND system_copy IS NULL AND replaced_turn IS NOT NULL"),
            0
        );
    }
}

#[test]
fn approving_an_ordinary_reviewer_alongside_a_system_copy_can_replace_its_limit() {
    let mut work = failed_reviewers(false);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let system = named(experiment(), "reviewer");
    let choices = [replacing(&work, 0, 0, writer), replacing(&work, 0, 1, system)];
    let card = group_card(&mut work, "again", &choices);
    let given = allow_group(&mut work, &card);
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    assert!(given["tasks"][1]["system_copy"].is_object(), "{given}");
    assert_eq!(
        work.pair
            .count("tasks WHERE limited_to='files-only' AND system_copy IS NULL AND replaced_turn IS NOT NULL"),
        1
    );
}

#[test]
fn an_open_card_keeps_its_original_task_when_the_person_changes_the_placement() {
    for moved in [false, true] {
        for retry_copy in [false, true] {
            let ordinary = asking::asks("opencode", "parent");
            let mut work = failed_group(&[ordinary.clone(), experiment()]);
            asking::ask_before(&mut work.pair);
            let retry = replacing(&work, 0, 0, ordinary.clone());
            let card = group_card(&mut work, "retry", &[retry]);
            let other = if retry_copy {
                replacing(&work, 0, 1, experiment())
            } else {
                replacing(&work, 0, 0, ordinary)
            };
            approve_other(&mut work, other);
            let answer = if moved { "in-system-copy" } else { "once" };
            assert_eq!(work.pair.answer(&card, answer)["reply"], "ok");
            let reply = work.pair.next();
            assert_eq!(reply["ok"], retry_copy, "{reply}");
            assert_eq!(
                work.pair.count("meta WHERE key GLOB 'task_retry:*'"),
                1 + i64::from(retry_copy && !moved)
            );
            assert_eq!(
                work.pair.count("tasks WHERE replaced_turn IS NOT NULL"),
                i64::from(retry_copy && moved)
            );
            assert_eq!(asking::tasks(&work.pair), 3 + i64::from(retry_copy));
        }
    }
}

fn change_saved_reviewer(work: &Working, path: &str, value: &str) {
    let changed = work
        .pair
        .db
        .execute(
            "UPDATE meta SET value=json_set(value,?1,?2)
             WHERE key IN (SELECT 'task_role:'||id FROM tasks WHERE limited_to='files-only' AND system_copy IS NULL)
             AND value->>'$.name'='reviewer' AND value->>'$.choice.members[0].role'='reviewer'",
            [path, value],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[test]
fn an_inconsistent_role_cannot_erase_the_reviewers_limit() {
    for (path, value) in [
        ("$.choice.members[0].role", "researcher"),
        ("$.choice.members[0].blob", "different"),
        ("$.name", "researcher"),
    ] {
        let mut work = failed_reviewers(false);
        change_saved_reviewer(&work, path, value);
        rejects_damaged_choice(&mut work);
    }
}

#[test]
fn an_inconsistent_role_cannot_take_another_teammates_retry() {
    let reader = asking::asks("opencode", "files-only");
    let mut work = failed_group(&[named(reader.clone(), "reviewer")]);
    change_saved_reviewer(&work, "$.choice.members[0].role", "researcher");
    let different = replacing(&work, 0, 0, named(reader, "researcher"));
    let reply = asking::reply(&mut work.pair, asking::request("different", &[different]));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    assert_eq!(asking::tasks(&work.pair), 1);
}

#[test]
fn a_matching_system_copy_option_keeps_an_unrelated_siblings_retry() {
    let sibling = asking::assign("fake");
    let mut work = failed_group(&[sibling.clone(), experiment()]);
    let ordinary = replacing(&work, 0, 1, asking::asks("opencode", "parent"));
    let card = group_card(&mut work, "replace", &[ordinary]);
    assert_eq!(work.pair.answer(&card, "in-system-copy")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    let retried = work
        .pair
        .count("tasks t JOIN meta m ON m.key='task_retry:'||t.id WHERE t.system_copy IS NOT NULL");
    let replaced = work.pair.count("tasks WHERE replaced_turn IS NOT NULL");
    assert_eq!((retried, replaced), (1, 0), "{card}");
    let sibling = replacing(&work, 0, 0, sibling);
    asking::receipt(&asking::reply(&mut work.pair, asking::request("other", &[sibling])));
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 2);
}

#[test]
fn an_open_replacement_card_cannot_reuse_the_same_system_copy_retry() {
    let members = [experiment(), asking::assign("fake")];
    for count in 1..=members.len() {
        let mut work = failed_group(&members[..count]);
        asking::ask_before(&mut work.pair);
        let ordinary = replacing(&work, 0, 0, asking::asks("opencode", "parent"));
        let card = group_card(&mut work, "replace", &[ordinary]);
        let retry = replacing(&work, 0, 0, experiment());
        approve_other(&mut work, retry);
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
        assert_eq!(work.pair.answer(&card, "in-system-copy")["reply"], "ok");
        let reply = work.pair.next();
        assert_eq!(reply["ok"], false, "{reply} {card}");
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
        assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
        assert_eq!(asking::tasks(&work.pair), 1 + count as i64);
    }
}

#[test]
fn finishing_a_system_copy_retry_keeps_the_ordinary_reviewers_limit() {
    let mut work = failed_reviewers(false);
    let writer = named(asking::asks("opencode", "parent"), "reviewer");
    let system = replacing(&work, 0, 1, writer);
    let card = replacement(&mut work, system);
    assert_eq!(work.pair.answer(&card, "in-system-copy")["reply"], "ok");
    let given = asking::receipt(&work.pair.next());
    let task = &given["tasks"][0];
    assert!(task["system_copy"].is_object(), "{given}");
    assert_eq!(work.pair.count("tasks WHERE replaced_turn IS NOT NULL"), 0);
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    finish_experiment(&mut work, task, &experiment());
    finish_report(&mut work, 2);
    check_reviewer_limit(&mut work);
}

fn finish_experiment(work: &mut Working, task: &Value, assignment: &Value) {
    let child = task["child"].as_str().unwrap();
    open_on(
        work,
        child,
        "trial",
        task["mode"].as_str().unwrap(),
        assignment["model"].as_str().unwrap(),
    );
    until(work, "system copy ready", |work| {
        work.pair.count("tasks WHERE system_copy->>'$.state'='ready'") == 1
    });
    work.finishes(child, 1);
}

#[test]
fn a_role_with_no_saved_choice_cannot_turn_into_an_unnamed_retry() {
    let reader = asking::asks("opencode", "files-only");
    let mut work = failed_group(&[named(reader.clone(), "reviewer")]);
    let changed = work
        .pair
        .db
        .execute(
            "UPDATE meta SET value=json_remove(value,'$.choice') WHERE key GLOB 'task_role:*' AND value->>'$.name'='reviewer'",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let reader = replacing(&work, 0, 0, reader);
    let reply = asking::reply(&mut work.pair, asking::request("different", &[reader]));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    assert_eq!(asking::tasks(&work.pair), 1);
}

#[test]
fn a_refused_reviewer_keeps_its_limit_beside_a_new_copy_after_a_successful_retry() {
    let mut work = failed_reviewers(false);
    let reader = named(asking::asks("opencode", "files-only"), "reviewer");
    let mut request = asking::request("retry", &[replacing(&work, 0, 0, reader.clone())]);
    request["report"] = json!("group");
    let given = asking::receipt(&asking::reply(&mut work.pair, request));
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, reader["model"].as_str().unwrap());
    work.finishes(child, 1);
    finish_report(&mut work, 2);
    check_reviewer_limit(&mut work);
    let new_system = with("codex", &json!({"access":"parent","workspace":{"type":"system_copy"}}));
    let card = group_card(&mut work, "mixed", &[new_system.clone(), refused_trials()[1].clone()]);
    let given = allow_group(&mut work, &card);
    assert!(given["tasks"][0]["system_copy"].is_object(), "{given}");
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    let left = work.pair.count(
        "tasks WHERE limited_to='files-only' AND system_copy IS NULL AND state='failed' AND replaced_turn IS NULL",
    );
    finish_experiment(&mut work, &given["tasks"][0], &new_system);
    finish_report(&mut work, 3);
    check_reviewer_limit(&mut work);
    assert_eq!(left, 1);
}

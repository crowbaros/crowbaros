mod linked;

use super::*;
use crowbar_protocol::lever::{GoalContinuation, GoalContinuationState as State, GoalHold};
use serde_json::json;

fn work(tree: &Tree, query: &ProjectGoals, index: usize) -> Vec<GoalContinuation> {
    let page = tree.store.project_goals(query, false).unwrap();
    assert_eq!(page.goals[index].state, GoalState::Open);
    page.goals.into_iter().nth(index).unwrap().continuations
}

fn proof_wait(id: &str) -> WaitRecord {
    WaitRecord {
        id: id.into(),
        thread_id: "book".into(),
        kind: "file_changed".into(),
        spec: json!({"path":"proof.pdf","note":"Check the proof before publication."}).to_string(),
        what: "proof.pdf changes".into(),
        repeat: false,
        held: None,
        held_at: None,
        lifted_at: None,
        next_at: None,
        pending: None,
        fired: Vec::new(),
        turns: 0,
        created_at: 10,
    }
}

fn file_wait(tree: &Tree, id: &str) -> WaitRecord {
    let record = proof_wait(id);
    tree.store
        .insert_wait_on(&record, Some(tree.last_turn("book")), &[])
        .unwrap();
    record
}

fn receive(tree: &Tree, wait: &WaitRecord, bytes: u64) -> WaitRecord {
    let event =
        json!({"event":"file_changed","file":{"path":"proof.pdf","change":"written","observed":{"bytes":bytes}}});
    tree.store.set_wait_pending(&wait.id, Some(&event.to_string())).unwrap();
    tree.store.wait(&wait.id).unwrap().unwrap()
}

#[test]
fn goal_continuation_links_follow_the_exact_wait_turn_and_authority_on_every_read() {
    use crowbar_protocol::lever::{GoalDestination, GoalLink, OpenGoalSource};
    let (tree, query, [first, other]) = setup("goal-return-link");
    let source = start(&tree, &message(&first, 1, "group")).unwrap();
    let wait = file_wait(&tree, "w-proof");
    tree.end("book", &TurnState::Done);
    let visit = |goal: &str, id: &str, turn, is_wait, history| OpenGoalSource {
        version: GOAL_VERSION,
        request: 1,
        project: query.project.clone(),
        thread: query.thread.clone(),
        goal: goal.into(),
        revision: 1,
        link: GoalLink {
            thread: query.thread.clone(),
            turn,
            target: GoalDestination::Continuation {
                id: id.into(),
                wait: is_wait,
                history,
            },
        },
    };
    let visible = |read: &OpenGoalSource| tree.store.goal_source_available(read, &[], &[]).unwrap();
    let original = visit(&first, &wait.id, source, true, false);
    assert!(visible(&original));
    let pending = receive(&tree, &wait, 9);
    let turn = tree.store.begin_wait_turn(&pending, "Proof", 28).unwrap();
    assert!(!visible(&original));
    for history in [false, true] {
        let active = visit(&first, &wait.id, turn, true, history);
        assert!(visible(&active));
        assert!(!visible(&visit(&other, &wait.id, turn, true, history)));
        assert!(!visible(&visit(&first, "w-else", turn, true, history)));
        assert!(!visible(&visit(&first, &wait.id, turn, false, history)));
        assert!(!visible(&visit(&first, &wait.id, source, true, history)));
        assert!(!tree.store.goal_source_available(&active, &[], &["book"]).unwrap());
    }
    tree.end("book", &TurnState::Done);
    tree.store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 31)
        .unwrap();
    assert!(!visible(&visit(&first, &wait.id, turn, true, false)));
    assert!(visible(&visit(&first, &wait.id, turn, true, true)));
    tree.close();
}

#[test]
fn goal_continuation_group_reports_once_in_assignment_order_after_a_newer_message() {
    let (tree, query, [first, _]) = setup("goal-group-return");
    let source = start(&tree, &message(&first, 1, "group")).unwrap();
    let tasks = tree
        .try_give("book", &["one", "two", "three"], &TaskReport::Group)
        .unwrap();
    let queued = queue(&tree, Some(&message(&first, 1, "newer")));
    tree.end("book", &TurnState::Done);
    for child in ["three", "two"] {
        tree.end(child, &TurnState::Done);
        assert!(tree.deliver("book").is_none());
        let entries = work(&tree, &query, 0);
        assert_eq!(entries.len(), 3);
        assert!(
            entries
                .iter()
                .all(|w| w.state == State::Waiting && w.return_turn.is_none())
        );
    }
    tree.end("one", &TurnState::Done);
    let report = TaskReturn {
        parent: "book".into(),
        group: tree.group_of(&tasks[0]),
        turn: source,
        tasks: tasks.clone(),
        recovered: false,
        cwd: "/tmp".into(),
        instance: "desk".into(),
    };
    assert!(tree.store.begin_result_turn(&report, "Too soon", 20, &[]).is_err());
    assert!(work(&tree, &query, 0).iter().all(|w| w.state == State::Pending));
    let latest = take(&tree, &queued).unwrap();
    tree.end("book", &TurnState::Done);
    let edit = request(
        &query,
        31,
        GoalChange::Edit {
            goal: first.clone(),
            expected_revision: 1,
            text: "Check the map before printing".into(),
            done_when: None,
            stop_when: Some("Wait for review".into()),
        },
    );
    tree.store.change_goal(&edit, false, GoalActor::Terminal, 22).unwrap();
    let (turn, received) = tree.deliver("book").unwrap();
    assert_eq!(received, tasks);
    let context = tree.store.goal_return_context("book", turn).unwrap().unwrap();
    assert_eq!(context["source_revision"], 1);
    assert_eq!(context["revision"], 2);
    assert_eq!(context["latest_message_turn"], latest);
    assert_eq!(context["latest_message"], queued.text);
    assert_eq!(context["text"], "Check the map before printing");
    assert_eq!(context["stop_when"], "Wait for review");
    tree.store.begin_goal_dispatch("book", turn).unwrap();
    tree.store.prompt_sent("book", turn).unwrap();
    tree.end("book", &TurnState::Done);
    assert!(tree.store.begin_result_turn(&report, "Already heard", 29, &[]).is_err());
    assert!(tree.deliver("book").is_none());
    let entries = work(&tree, &query, 0);
    assert_eq!(entries.len(), 3);
    for (entry, task) in entries.iter().zip(&tasks) {
        assert_eq!(entry.task.as_ref(), Some(task));
        assert_eq!(
            (entry.revision, entry.source_turn, entry.return_turn),
            (1, source, Some(turn))
        );
        assert_eq!(entry.state, State::Returned);
        assert_eq!(entry.thread, "book");
    }
    tree.close();
}

#[test]
fn goal_continuation_holds_a_group_before_or_after_claim_and_distinguishes_a_possible_handoff() {
    for stage in 0..=3 {
        let (mut tree, query, [goal, _]) = setup("goal-report-crash");
        let source = start(&tree, &message(&goal, 1, "group")).unwrap();
        let tasks = tree.try_give("book", &["one", "two"], &TaskReport::Group).unwrap();
        for child in ["book", "two", "one"] {
            tree.end(child, &TurnState::Done);
        }
        let claimed = (stage >= 1).then(|| tree.deliver("book").unwrap().0);
        if stage >= 2 {
            tree.store.begin_goal_dispatch("book", claimed.unwrap()).unwrap();
        }
        if stage == 3 {
            tree.store.prompt_sent("book", claimed.unwrap()).unwrap();
        }
        tree.reopen();
        assert!(tree.deliver("book").is_none());
        let entries = work(&tree, &query, 0);
        assert_eq!(entries.len(), 2);
        for (entry, task) in entries.iter().zip(tasks) {
            assert_eq!(entry.task.as_ref(), Some(&task));
            assert_eq!(entry.source_turn, source);
            assert_eq!(entry.return_turn, claimed);
            assert_eq!(entry.state, State::Held);
            assert_eq!(entry.reason.contains("Tasks"), stage == 0);
            assert_eq!(entry.reason.contains("before delivery"), stage == 1);
            assert_eq!(entry.reason.contains("may have reached"), stage >= 2);
            assert_eq!(tree.arrival(&task), if stage == 0 { "on-hold" } else { "arrived" });
        }
        tree.close();
    }
}

#[test]
fn goal_continuation_a_failed_condition_does_not_delay_other_goals() {
    let (tree, query, [first, second]) = setup("goal-failed-condition");
    start(&tree, &message(&first, 1, "checks")).unwrap();
    let tasks = tree
        .try_give_in_order(
            "book",
            &["pending", "failed", "review"],
            &[&[], &[], &[1, 2]],
            &TaskReport::Group,
        )
        .unwrap();
    tree.end("book", &TurnState::Done);
    tree.end("failed", &TurnState::Failed);
    let entries = work(&tree, &query, 0);
    let blocked = entries.iter().find(|w| w.task.as_ref() == Some(&tasks[2])).unwrap();
    assert_eq!(blocked.state, State::Blocked);
    assert!(blocked.reason.contains(&tasks[1]));
    assert!(!blocked.reason.contains(&tasks[0]));
    start(&tree, &message(&second, 1, "other")).unwrap();
    let other = tree.give("book", &["index"]);
    tree.end("book", &TurnState::Done);
    tree.end("index", &TurnState::Done);
    assert_eq!(tree.deliver("book").unwrap().1, other);
    tree.end("book", &TurnState::Done);
    assert_eq!(work(&tree, &query, 1)[0].state, State::Returned);
    tree.end("pending", &TurnState::Done);
    assert_eq!(tree.deliver("book").unwrap().1, tasks);
    tree.end("book", &TurnState::Done);
    assert!(tree.deliver("book").is_none());
    assert_eq!(work(&tree, &query, 0)[2].state, State::Blocked);
    tree.close();
}

#[test]
fn goal_continuation_names_the_failed_prerequisite_and_keeps_an_independent_result() {
    let (tree, query, [first, second]) = setup("goal-remaining");
    start(&tree, &message(&first, 1, "checks")).unwrap();
    let tasks = tree
        .try_give_in_order("book", &["build", "review"], &[&[], &[1]], &TaskReport::Group)
        .unwrap();
    tree.end("book", &TurnState::Done);
    let before = work(&tree, &query, 0);
    assert!(
        before
            .iter()
            .any(|w| w.state == State::Waiting && w.reason.contains(&tasks[0]))
    );
    start(&tree, &message(&second, 1, "other")).unwrap();
    let other = tree.give("book", &["index"]);
    tree.end("book", &TurnState::Done);
    tree.end("build", &TurnState::Failed);
    assert_eq!(tree.state(&tasks[1]), "failed");
    assert!(tree.start().is_empty());
    let entries = work(&tree, &query, 0);
    let blocked = entries.iter().find(|w| w.task.as_ref() == Some(&tasks[1])).unwrap();
    assert_eq!(blocked.state, State::Blocked);
    assert!(blocked.reason.contains(&tasks[0]) && blocked.reason.contains("remaining"));
    tree.end("index", &TurnState::Done);
    let correct = request(
        &query,
        10,
        GoalChange::Correct {
            goal: first,
            expected_revision: 1,
            text: "Review the draft by hand".into(),
            done_when: None,
            stop_when: None,
        },
    );
    tree.store.change_goal(&correct, false, GoalActor::Drawer, 22).unwrap();
    let (turn, delivered) = tree.deliver("book").unwrap();
    assert_eq!(delivered, other);
    assert_eq!(
        tree.store.goal_return_context("book", turn).unwrap().unwrap()["goal"],
        second
    );
    tree.end("book", &TurnState::Done);
    assert!(tree.deliver("book").is_none());
    assert!(
        work(&tree, &query, 0)
            .iter()
            .all(|w| w.state == State::Held && w.return_turn.is_none())
    );
    assert_eq!(work(&tree, &query, 1)[0].state, State::Returned);
    tree.close();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn goal_continuation_never_promotes_a_process_failure_or_an_unknown_exit_to_success(
        (code,signal) in prop_oneof![
            Just((Some(0),None)),Just((None,None)),
            (1..=255).prop_map(|n| (Some(n),None)),(1..=64).prop_map(|n| (None,Some(n)))
        ]
    ) {
        let (tree, query, [goal, _]) = setup("goal-process-exit");
        let source = start(&tree, &message(&goal, 1, "process")).unwrap();
        let wait = WaitRecord {
            kind: "process_exited".into(),
            spec: json!({"pid":42,"note":"Check the output."}).to_string(),
            what: "Process 42 ends".into(),
            pending: Some(json!({"event":"process_exited","process":{"pid":42,"exit_code":code,"signal":signal}}).to_string()),
            ..proof_wait("checker")
        };
        tree.store.insert_wait_on(&wait, Some(source), &[]).unwrap();
        tree.end("book", &TurnState::Done);
        let turn = tree.store.begin_wait_turn(&wait,"Read the result",23).unwrap();
        tree.store.append_answer("book",turn,"The build passed.",24).unwrap();
        tree.end("book", &TurnState::Done);
        let entry = work(&tree,&query,0).remove(0);
        let failed = signal.is_some() || code.is_some_and(|n| n != 0);
        prop_assert_eq!(entry.state, if failed {State::Blocked} else {State::Returned});
        let observation = entry.observed.unwrap();
        prop_assert_eq!(observation.contains("Exit status unknown"), code.is_none() && signal.is_none());
        prop_assert!(!observation.contains("passed"));
        prop_assert_eq!(entry.plan.as_deref(), Some("Check the output."));
        tree.close();
    }

    #[test]
    fn goal_continuation_claims_the_first_receipt_once_across_lost_and_duplicate_events(
        first in 2u64..65536, duplicates in prop::collection::vec(0u64..=1,0..5),
        before in any::<bool>(), after in any::<bool>()
    ) {
        let (mut tree,query,[goal,_])=setup("goal-receipt");
        let source=start(&tree,&message(&goal,1,"wait")).unwrap();
        let wait=file_wait(&tree,"one");
        tree.end("book",&TurnState::Done);
        if before {tree.reopen();}
        let waiting=work(&tree,&query,0);
        prop_assert_eq!(&waiting[0].state,&State::Waiting);
        let pending=receive(&tree,&wait,first);
        if after {tree.reopen();}
        for bytes in duplicates {
            prop_assert_eq!(receive(&tree,&wait,bytes),pending.clone());
        }
        let view=work(&tree,&query,0);
        prop_assert_eq!(&view[0].state,&State::Pending);
        let turn=tree.store.begin_wait_turn(&pending,"A proof changed",31).unwrap();
        prop_assert_eq!(turn,source+1);
        prop_assert!(tree.store.wait(&wait.id).unwrap().is_none());
        tree.store.begin_goal_dispatch("book",turn).unwrap();
        tree.store.prompt_sent("book",turn).unwrap();
        tree.end("book",&TurnState::Done);
        tree.reopen();
        prop_assert!(tree.store.begin_wait_turn(&pending,"Duplicate",33).is_err());
        let view=work(&tree,&query,0);
        prop_assert_eq!(view.len(),1);
        let w=&view[0];
        prop_assert_eq!(&w.state,&State::Returned);
        prop_assert_eq!((w.source_turn,w.return_turn,w.revision),(source,Some(turn),1));
        prop_assert_eq!(w.folder.as_str(),"/tmp");
        prop_assert_eq!(w.plan.as_deref(),Some("Check the proof before publication."));
        let expected=format!("{first} bytes");
        prop_assert!(w.observed.as_ref().unwrap().contains(&expected));
        tree.close();
    }
}

#[test]
fn goal_continuation_distinguishes_a_claim_from_a_possible_handoff_and_never_resends() {
    for stage in 0..3 {
        let (mut tree, query, [goal, _]) = setup("goal-wake-crash");
        start(&tree, &message(&goal, 1, "wait")).unwrap();
        let wait = receive(&tree, &file_wait(&tree, "first"), 88);
        tree.end("book", &TurnState::Done);
        let turn = tree.store.begin_wait_turn(&wait, "Read the proof", 23).unwrap();
        if stage >= 1 {
            tree.store.begin_goal_dispatch("book", turn).unwrap();
            assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
        }
        if stage == 2 {
            tree.store.prompt_sent("book", turn).unwrap();
        }
        tree.reopen();
        assert!(tree.store.begin_wait_turn(&wait, "Duplicate", 34).is_err());
        assert!(tree.store.wait(&wait.id).unwrap().is_none());
        let entries = work(&tree, &query, 0);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].state, State::Held);
        assert_eq!(entries[0].return_turn, Some(turn));
        assert_eq!(entries[0].reason.contains("may have reached"), stage > 0);
        assert_eq!(entries[0].reason.contains("before delivery"), stage == 0);
        assert!(entries[0].observed.as_deref().unwrap().contains("88 bytes"));
        tree.close();
    }
}

#[test]
fn goal_continuation_rechecks_authority_at_claim_and_immediately_before_dispatch() {
    for (change, expected) in [
        ("UPDATE threads SET mode='read-only' WHERE id='book'", "goal-access"),
        (
            "UPDATE threads SET harness_instance='other' WHERE id='book'",
            "goal-access",
        ),
        ("UPDATE threads SET model='different' WHERE id='book'", "goal-access"),
        ("UPDATE threads SET cwd='/different' WHERE id='book'", "goal-folder"),
        ("UPDATE threads SET archived=1 WHERE id='book'", "goal-folder"),
        (
            "UPDATE projects SET visibility='missing' WHERE id='p-book'",
            "goal-folder",
        ),
        ("UPDATE threads SET waits_stopped=1 WHERE id='book'", "goal-access"),
    ] {
        for claimed in [false, true] {
            let (tree, _, [goal, _]) = setup("goal-fresh-access");
            start(&tree, &message(&goal, 1, "work")).unwrap();
            let wait = set_wait(&tree, "book", "event", false);
            tree.end("book", &TurnState::Done);
            let turn = claimed.then(|| tree.store.begin_wait_turn(&wait, "Check it", 23).unwrap());
            tree.store.conn.execute_batch(change).unwrap();
            let wake = turn.map_or(GoalWake::Wait(&wait.id), GoalWake::Turn);
            assert_eq!(
                tree.store.goal_wake_hold("book", wake).unwrap(),
                Some(expected),
                "{change}"
            );
            if let Some(turn) = turn {
                assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
            } else {
                assert!(tree.store.begin_wait_turn(&wait, "Wrong target", 24).is_err());
            }
            tree.close();
        }
    }
}

#[test]
fn goal_continuation_a_stopped_claim_explains_earlier_instructions_once() {
    let (tree, query, [goal, _]) = setup("goal-stopped-claim");
    start(&tree, &message(&goal, 1, "work")).unwrap();
    let wait = set_wait(&tree, "book", "event", false);
    tree.end("book", &TurnState::Done);
    let turn = tree.store.begin_wait_turn(&wait, "Check it", 23).unwrap();
    tree.store
        .change_goal(&stop(&query, &goal, 1), false, GoalActor::Drawer, 24)
        .unwrap();
    assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
    let history = ProjectGoals {
        goal: Some(goal),
        ..query
    };
    let page = tree.store.project_goals(&history, false).unwrap();
    let original = page.goals.iter().find(|revision| revision.revision == 1).unwrap();
    let entry = &original.continuations[0];
    assert_eq!(entry.return_turn, Some(turn));
    assert_eq!(entry.state, State::Held);
    assert_eq!(
        entry
            .reason
            .to_ascii_lowercase()
            .matches("earlier instructions")
            .count(),
        1,
        "{}",
        entry.reason
    );
    tree.close();
}

#[test]
fn goal_continuation_a_claimed_group_rechecks_the_harness_before_dispatch() {
    let (tree, query, [goal, _]) = setup("goal-claimed-access");
    tree.store.set_report_harnesses(&["desk".into()], &[]).unwrap();
    start(&tree, &message(&goal, 1, "check")).unwrap();
    tree.try_give("book", &["one"], &TaskReport::Group).unwrap();
    tree.end("book", &TurnState::Done);
    tree.end("one", &TurnState::Done);
    let (turn, _) = tree.deliver("book").unwrap();
    tree.store.set_report_harnesses(&[], &["desk".into()]).unwrap();
    assert_eq!(tree.store.goal_wake_hold("book", GoalWake::Turn(turn)).unwrap(), None);
    tree.store.set_report_harnesses(&[], &[]).unwrap();
    assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
    tree.end("book", &TurnState::Failed);
    tree.store.set_report_harnesses(&["desk".into()], &[]).unwrap();
    let entry = work(&tree, &query, 0).remove(0);
    assert_eq!(entry.return_turn, Some(turn));
    assert_eq!(entry.state, State::Held);
    assert!(entry.reason.contains("harness changed"), "{}", entry.reason);
    assert!(tree.deliver("book").is_none());
    tree.close();
}

#[test]
fn goal_continuation_keeps_a_newer_message_ahead_of_a_claimed_return() {
    let (mut tree, query, [goal, _]) = setup("goal-message-after-claim");
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let wait = receive(&tree, &file_wait(&tree, "proof"), 53);
    tree.end("book", &TurnState::Done);
    let turn = tree.store.begin_wait_turn(&wait, "Check the file", 23).unwrap();
    let newer = queue(&tree, Some(&message(&goal, 1, "newer")));
    assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
    tree.end("book", &TurnState::Failed);
    let next = take(&tree, &newer).unwrap();
    assert!(next > turn);
    tree.store.begin_goal_dispatch("book", next).unwrap();
    tree.end("book", &TurnState::Done);
    tree.reopen();
    assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
    let entries = work(&tree, &query, 0);
    assert_eq!(entries[0].state, State::Held);
    assert_eq!(entries[0].return_turn, Some(turn));
    assert!(entries[0].reason.contains("newer message"));
    assert!(entries[0].observed.as_deref().unwrap().contains("53 bytes"));
    tree.close();
}

#[test]
fn goal_continuation_marks_a_child_return_without_giving_it_the_owners_goal() {
    let (mut tree, query, [goal, _]) = setup("goal-child-return");
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    let wait = set_wait(&tree, "reader", "once", false);
    tree.end("book", &TurnState::Done);
    tree.end("reader", &TurnState::Done);
    let turn = tree.store.begin_wait_turn(&wait, "Check the file", 23).unwrap();
    let context = tree.store.goal_return_context("reader", turn).unwrap().unwrap();
    assert_eq!(
        context,
        json!({"assignment":task,"source_turn":1,"folder":"/tmp","copy":null})
    );
    tree.store.begin_goal_dispatch("reader", turn).unwrap();
    tree.reopen();
    let entries = work(&tree, &query, 0);
    let entry = entries.iter().find(|e| e.wait.as_ref() == Some(&wait.id)).unwrap();
    assert_eq!(entry.thread, "reader");
    assert_eq!(entry.return_turn, Some(turn));
    assert_eq!(entry.state, State::Held);
    assert!(entry.reason.contains("may have reached"));
    assert!(tree.store.begin_goal_dispatch("reader", turn).is_err());
    tree.close();
}

#[test]
fn goal_continuation_releases_only_the_goals_wait_checks_when_a_branch_becomes_independent() {
    let (tree, query, [goal, _]) = setup("goal-independent-waits");
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let parent = tree.give("book", &["separate"]).remove(0);
    let nested = tree.give("separate", &["reader"]).remove(0);
    let group = tree.group_of(&nested);
    let ordinary = wait(&tree, "reader", "held");
    tree.store.hold_wait(&ordinary.id, "stop", 19).unwrap();
    let wait = WaitRecord {
        id: "file".into(),
        kind: "file_changed".into(),
        spec: json!({"path":"proof.pdf","note":"Review it.","goal_folder":"first","goal_root":"root","goal_file":null})
            .to_string(),
        repeat: false,
        pending: None,
        ..ordinary.clone()
    };
    tree.store
        .insert_wait_on(&wait, Some(tree.last_turn("reader")), &[])
        .unwrap();
    assert!(
        work(&tree, &query, 0)
            .iter()
            .any(|item| item.wait.as_deref() == Some("file"))
    );
    assert!(!tree.store.promote("separate", &parent).unwrap().is_empty());
    assert!(work(&tree, &query, 0).is_empty());
    tree.store
        .change_goal(&stop(&query, &goal, 1), false, GoalActor::Drawer, 21)
        .unwrap();
    let detached = tree.store.wait(&wait.id).unwrap().unwrap();
    let spec: serde_json::Value = serde_json::from_str(&detached.spec).unwrap();
    assert_eq!(spec, json!({"path":"proof.pdf","note":"Review it."}));
    assert!(detached.held.is_none());
    assert_eq!(
        tree.store.wait(&ordinary.id).unwrap().unwrap().held.as_deref(),
        Some("stop")
    );
    tree.store.hold_wait(&wait.id, "moved", 21).unwrap();
    let lifted = tree.store.lift_waits("reader", 22).unwrap();
    assert_eq!(lifted.len(), 2);
    assert!(lifted.iter().all(|wait| wait.held.is_none()));
    for _ in 0..3 {
        assert!(tree.store.failed_goal_wait(&wait.id, None, 22).unwrap().is_none());
        assert!(
            tree.store
                .goal_wake_failed(GoalWake::Group(&group), None)
                .unwrap()
                .is_none()
        );
    }
    tree.close();
}

#[test]
fn goal_continuation_a_persons_next_instruction_precedes_an_ordered_start_for_that_goal() {
    for next in [None, Some(0), Some(1)] {
        let (tree, query, goals) = setup("goal-ordered-message");
        start(&tree, &message(&goals[0], 1, "order")).unwrap();
        let tasks = tree
            .try_give_in_order("book", &["check", "review"], &[&[], &[1]], &TaskReport::Group)
            .unwrap();
        let next_message = next.map(|index| message(&goals[index], 1, "next"));
        let queued = queue(&tree, next_message.as_ref());
        tree.end("check", &TurnState::Done);
        let review = &tasks[1];
        let waiting_for_message = || {
            let entries = work(&tree, &query, 0);
            let task = entries
                .iter()
                .find(|entry| entry.task.as_ref() == Some(review))
                .unwrap();
            assert_eq!(task.state, State::Waiting);
            task.reason.contains("message")
        };
        assert_eq!(waiting_for_message(), next != Some(1));
        if next == Some(1) {
            assert_eq!(tree.start(), std::slice::from_ref(review));
        } else {
            assert!(tree.store.due_task(review).unwrap().is_none());
            assert!(
                tree.store
                    .begin_waiting(review, &ordinary("review", "full-access"), 22, PROJECT_LIMIT)
                    .unwrap()
                    .is_none()
            );
        }
        tree.end("book", &TurnState::Done);
        take(&tree, &queued).unwrap();
        if next != Some(1) {
            assert!(tree.store.due_task(review).unwrap().is_none());
            assert!(waiting_for_message());
            tree.end("book", &TurnState::Done);
            assert!(!waiting_for_message());
            assert_eq!(tree.start(), std::slice::from_ref(review));
        }
        tree.close();
    }
}

fn decline(tree: &Tree, thread: &str, turn: u64, kind: &str, answer: &str) {
    let ask = tree
        .store
        .insert_request(
            &NewRequest {
                thread_id: thread,
                turn_number: turn,
                act: None,
                subagent: None,
                kind,
                title: "Publish the proof",
                detail: None,
                path: None,
                answers: &[(answer.into(), "No".into())],
                questions: &[],
            },
            10,
        )
        .unwrap();
    tree.store
        .end_request(&ask.id, &RequestState::Answered, Some(answer), &BTreeMap::new(), 11)
        .unwrap();
}

#[test]
fn goal_continuation_declined_child_holds_its_dependents_and_report_but_not_independent_work() {
    #[derive(Clone, Copy)]
    enum Child {
        Attached,
        Deleted,
        Independent,
        IndependentThenDeleted,
        IndependentWhileWorking,
        IndependentWhileWorkingThenDeleted,
        IndependentWithDelegates,
        IndependentWithDelegatesThenDeleted,
    }
    use Child::*;
    for child in ["check", "index"] {
        for state in [
            Attached,
            Deleted,
            Independent,
            IndependentThenDeleted,
            IndependentWhileWorking,
            IndependentWhileWorkingThenDeleted,
            IndependentWithDelegates,
            IndependentWithDelegatesThenDeleted,
        ] {
            let nested = matches!(state, IndependentWithDelegates | IndependentWithDelegatesThenDeleted);
            let running = nested || matches!(state, IndependentWhileWorking | IndependentWhileWorkingThenDeleted);
            let remove = matches!(
                state,
                Deleted
                    | IndependentThenDeleted
                    | IndependentWhileWorkingThenDeleted
                    | IndependentWithDelegatesThenDeleted
            );
            let promote = !matches!(state, Attached | Deleted);
            let (mut tree, query, [goal, _]) = setup("goal-declined-prerequisite");
            let source = start(&tree, &message(&goal, 1, "release")).unwrap();
            let tasks = tree
                .try_give_in_order(
                    "book",
                    &["check", "index", "review"],
                    &[&[], &[], &[1]],
                    &TaskReport::Group,
                )
                .unwrap();
            let declined = tasks[usize::from(child == "index")].clone();
            let delegated = nested.then(|| tree.give(child, &["helper"]));
            if running {
                assert!(!tree.store.promote(child, &declined).unwrap().is_empty());
            }
            decline(&tree, child, tree.last_turn(child), "request_secret", "declined");
            if let Some(delegated) = delegated {
                tree.end(child, &TurnState::Done);
                tree.end("helper", &TurnState::Done);
                assert_eq!(tree.deliver(child), Some((2, delegated)));
                assert_eq!(tree.child(&declined).turn, 2);
            }
            tree.end("book", &TurnState::Done);
            tree.end("check", &TurnState::Done);
            let retire = |now| {
                if promote && !running {
                    assert!(!tree.store.promote(child, &declined).unwrap().is_empty());
                }
                if remove {
                    tree.store.delete_thread(child, now).unwrap();
                }
            };
            if child == "check" {
                retire(20);
            }
            tree.end("index", &TurnState::Done);
            if child == "check" {
                let reason = tree
                    .store
                    .begin_waiting(&tasks[2], &ordinary("review", "full-access"), 21, PROJECT_LIMIT)
                    .unwrap_err();
                assert!(reason.contains("declined"));
                tree.store.not_started(&tasks[2], &reason, 21).unwrap();
            } else {
                assert_eq!(tree.start(), [tasks[2].clone()]);
                tree.end("review", &TurnState::Done);
            }
            let report = TaskReturn {
                parent: "book".into(),
                group: tree.group_of(&tasks[0]),
                turn: source,
                tasks,
                recovered: false,
                cwd: "/tmp".into(),
                instance: "desk".into(),
            };
            let reason = tree
                .store
                .goal_wake_hold("book", GoalWake::Group(&report.group))
                .unwrap();
            assert_eq!(reason, Some("goal-denied"));
            assert!(
                tree.store
                    .begin_result_turn(&report, "Release", 22, &[])
                    .unwrap_err()
                    .contains("declined")
            );
            tree.store.hold_goal_return(&report, reason.unwrap()).unwrap();
            if child == "index" {
                retire(23);
            }
            if promote || remove {
                tree.reopen();
            }
            tree.keep_sessions();
            let action = RecoveryAction::ReturnResults {};
            assert!(tree.offered("book", &report.tasks[0], &action).is_none());
            let saved = tree.store.group_tasks("book", &report.group).unwrap();
            assert!(
                saved
                    .iter()
                    .all(|task| task.recovery.unwrap().return_hold == Some(GoalHold::Declined))
            );
            let request = crowbar_protocol::lever::RecoverTasks {
                thread: "book".into(),
                group: report.group.clone(),
                revision: saved[0].recovery.unwrap().revision,
                action,
            };
            assert!(tree.store.recovery_plan(&request, &folder()).unwrap().is_none());
            assert_eq!(tree.delivery(&report.tasks[0]), "held");
            assert!(tree.deliver("book").is_none());
            let entries = work(&tree, &query, 0);
            if promote && !remove {
                assert_eq!(entries.len(), 2);
                assert!(entries.iter().all(|w| w.task.as_ref() != Some(&declined)));
            } else {
                assert_eq!(entries.len(), 3);
            }
            assert!(
                entries
                    .iter()
                    .all(|w| w.state == State::Held && w.reason.contains("declined"))
            );
            tree.close();
        }
    }
}

#[test]
fn goal_continuation_only_a_linked_follow_up_can_hold_work_after_a_child_becomes_independent() {
    for linked in [false, true] {
        let (mut tree, _, [goal, _]) = setup("goal-follow-up-decision");
        start(&tree, &message(&goal, 1, "check")).unwrap();
        let tasks = tree
            .try_give_in_order(
                "book",
                &["check", "index", "review"],
                &[&[], &[], &[1]],
                &TaskReport::Group,
            )
            .unwrap();
        let source = tree.last_turn("check");
        tree.end("book", &TurnState::Done);
        tree.end("check", &TurnState::Done);
        let promote = || assert!(!tree.store.promote("check", &tasks[0]).unwrap().is_empty());
        if !linked {
            promote();
        }
        let next = tree.follow_up("check");
        if linked {
            tree.store.inherit_goal("check", next, source).unwrap();
        }
        decline(&tree, "check", next, "request_secret", "declined");
        tree.end("check", &TurnState::Done);
        if linked {
            promote();
        }
        tree.end("index", &TurnState::Done);
        tree.reopen();
        let group = tree.group_of(&tasks[0]);
        let wake = GoalWake::Assignment {
            group: &group,
            task: &tasks[2],
        };
        assert_eq!(
            tree.store.goal_wake_hold("book", wake).unwrap(),
            linked.then_some("goal-denied")
        );
        if !linked {
            assert_eq!(tree.start(), std::slice::from_ref(&tasks[2]));
        }
        tree.close();
    }
}

#[test]
fn goal_continuation_denial_holds_only_that_work_and_a_later_message_does_not_lift_the_wait() {
    let (mut tree, query, [first, second]) = setup("goal-no");
    let source = start(&tree, &message(&first, 1, "first")).unwrap();
    let wait = receive(&tree, &file_wait(&tree, "first"), 53);
    let tasks = tree
        .try_give_in_order("book", &["check", "publish"], &[&[], &[1]], &TaskReport::Group)
        .unwrap();
    decline(&tree, "book", source, "other", "no");
    tree.end("check", &TurnState::Done);
    assert!(
        tree.store
            .begin_waiting(&tasks[1], &ordinary("publish", "full-access"), 21, 12)
            .is_err()
    );
    assert!(
        tree.store
            .not_started(&tasks[1], "You declined the request.", 21)
            .is_ok()
    );
    tree.end("book", &TurnState::Done);
    let reason = tree.store.goal_wake_hold("book", GoalWake::Wait(&wait.id)).unwrap();
    assert_eq!(reason, Some("goal-denied"));
    assert!(tree.store.begin_wait_turn(&wait, "Declined", 22).is_err());
    tree.store.failed_goal_wait(&wait.id, reason, 22).unwrap().unwrap();
    assert!(
        tree.store
            .failed_goal_wait(&wait.id, Some("goal-folder"), 23)
            .unwrap()
            .is_none()
    );
    tree.reopen();
    assert_eq!(
        tree.store.wait(&wait.id).unwrap().unwrap().held.as_deref(),
        Some("goal-denied")
    );
    start(&tree, &message(&second, 1, "second")).unwrap();
    let other = set_wait(&tree, "book", "second", false);
    assert!(tree.store.lift_waits("book", 33).unwrap().is_empty());
    tree.end("book", &TurnState::Done);
    let turn = tree.store.begin_wait_turn(&other, "Other", 34).unwrap();
    assert_eq!(
        tree.store.goal_return_context("book", turn).unwrap().unwrap()["goal"],
        second
    );
    let entries = work(&tree, &query, 0);
    let saved = entries.iter().find(|w| w.wait.as_ref() == Some(&wait.id)).unwrap();
    assert_eq!(saved.state, State::Held);
    assert!(saved.reason.contains("declined"));
    assert!(saved.observed.as_deref().unwrap().contains("53 bytes"));
    tree.close();
}

#[test]
fn goal_continuation_stops_after_three_failed_starts_or_twelve_automatic_turns() {
    let (mut tree, query, [first, second]) = setup("goal-bounds");
    start(&tree, &message(&first, 1, "start")).unwrap();
    let repeated = wait(&tree, "book", "repeat");
    let limited = set_wait(&tree, "book", "retry", false);
    tree.end("book", &TurnState::Done);
    for attempt in 1..=3 {
        tree.reopen();
        let held = tree.store.failed_goal_wait(&limited.id, None, 31).unwrap();
        assert_eq!(held.is_some(), attempt == 3);
    }
    assert!(tree.store.begin_wait_turn(&limited, "Retry", 32).is_err());
    assert_eq!(
        tree.store.wait(&limited.id).unwrap().unwrap().held.as_deref(),
        Some("goal-retries")
    );
    for i in 0..12 {
        let ready = receive(&tree, &repeated, 10 + i);
        tree.store.begin_wait_turn(&ready, "Check", 35).unwrap();
        tree.end("book", &TurnState::Done);
    }
    let last = receive(&tree, &repeated, 88);
    assert_eq!(
        tree.store.goal_wake_hold("book", GoalWake::Wait(&last.id)).unwrap(),
        Some("goal-limit")
    );
    assert!(tree.store.begin_wait_turn(&last, "Again", 38).is_err());
    tree.store
        .failed_goal_wait(&last.id, Some("goal-limit"), 38)
        .unwrap()
        .unwrap();
    tree.reopen();
    let shown = work(&tree, &query, 0);
    for reason in ["limit for automatic turns", "after three checks"] {
        assert!(
            shown
                .iter()
                .any(|row| row.state == State::Held && row.reason.contains(reason)),
            "{reason}"
        );
    }
    assert!(tree.store.project_goals(&query, true).unwrap().goals[0].earlier_continuations);
    start(&tree, &message(&second, 1, "fresh")).unwrap();
    let other = set_wait(&tree, "book", "other", false);
    tree.end("book", &TurnState::Done);
    assert!(tree.store.begin_wait_turn(&other, "Start", 42).is_ok());
    tree.close();
}

#[test]
fn goal_continuation_held_group_refreshes_on_the_same_goal_and_access_changes() {
    let (tree, query, [first, second]) = setup("goal-held-group");
    tree.store.set_thread_model("book", "original", 3).unwrap();
    let source = start(&tree, &message(&first, 1, "initial")).unwrap();
    let tasks = tree.try_give("book", &["one"], &TaskReport::Group).unwrap();
    let repeated = wait(&tree, "book", "repeat");
    tree.end("book", &TurnState::Done);
    for i in 0..12 {
        let ready = receive(&tree, &repeated, 10 + i);
        tree.store.begin_wait_turn(&ready, "Check", 35).unwrap();
        tree.end("book", &TurnState::Done);
    }
    tree.end("one", &TurnState::Done);
    let report = TaskReturn {
        parent: "book".into(),
        group: tree.group_of(&tasks[0]),
        turn: source,
        tasks,
        recovered: false,
        cwd: "/tmp".into(),
        instance: "desk".into(),
    };
    let wake = GoalWake::Group(&report.group);
    assert_eq!(tree.store.goal_wake_hold("book", wake).unwrap(), Some("goal-limit"));
    tree.store.hold_goal_return(&report, "goal-limit").unwrap();
    tree.keep_sessions();
    let changes = || {
        tree.store
            .take_recovery_changes()
            .unwrap()
            .into_iter()
            .map(|(parent, task)| {
                assert_eq!(parent, "book");
                assert_eq!(task.group, report.group);
                task.recovery.unwrap().return_hold
            })
            .collect::<Vec<_>>()
    };
    let report_reason = || {
        work(&tree, &query, 0)
            .into_iter()
            .find(|item| item.task.as_ref() == report.tasks.first())
            .unwrap()
            .reason
    };
    assert_eq!(changes(), [Some(GoalHold::Limit)]);
    assert!(report_reason().contains("limit for automatic turns"));
    start(&tree, &message(&second, 1, "unrelated")).unwrap();
    tree.end("book", &TurnState::Done);
    assert!(changes().is_empty());
    start(&tree, &message(&first, 1, "continue")).unwrap();
    assert_eq!(changes(), [None]);
    assert!(report_reason().contains("Review the saved result"));
    tree.end("book", &TurnState::Done);
    let runnable = |instances: &[&str]| {
        let instances = instances.iter().map(ToString::to_string).collect::<Vec<_>>();
        tree.store.set_report_harnesses(&instances, &[]).unwrap();
    };
    runnable(&["desk"]);
    runnable(&["desk", "unrelated"]);
    assert!(changes().is_empty());
    runnable(&["unrelated"]);
    assert_eq!(changes(), [Some(GoalHold::Access)]);
    assert!(report_reason().contains("harness changed"));
    tree.store.set_report_harnesses(&[], &["desk".into()]).unwrap();
    assert!(changes().is_empty());
    assert!(report_reason().contains("harness changed"));
    runnable(&[]);
    assert!(changes().is_empty());
    runnable(&["desk"]);
    assert_eq!(changes(), [None]);
    assert!(report_reason().contains("Review the saved result"));
    tree.store.set_thread_model("book", "other", 40).unwrap();
    assert_eq!(changes(), [Some(GoalHold::Access)]);
    assert!(report_reason().contains("Access"));
    tree.store.set_thread_model("book", "original", 41).unwrap();
    assert_eq!(changes(), [None]);
    for (visibility, expected) in [("missing", Some(GoalHold::Folder)), ("visible", None)] {
        tree.store
            .conn
            .execute("UPDATE projects SET visibility=?1 WHERE id='p-book'", [visibility])
            .unwrap();
        assert_eq!(changes(), [expected]);
    }
    let next = start(&tree, &message(&first, 1, "check")).unwrap();
    changes();
    decline(&tree, "book", next, "other", "no");
    assert_eq!(changes(), [Some(GoalHold::Declined)]);
    assert!(report_reason().contains("declined"));
    tree.close();
}

#[test]
fn goal_continuation_refusing_a_note_does_not_cancel_a_wait() {
    let (tree, _, [first, _]) = setup("goal-note-decision");
    let turn = start(&tree, &message(&first, 1, "first")).unwrap();
    let ready = receive(&tree, &file_wait(&tree, "read"), 120);
    decline(&tree, "book", turn, "keep_note", "no");
    tree.end("book", &TurnState::Done);
    assert!(tree.store.begin_wait_turn(&ready, "Check", 23).is_ok());
    tree.close();
}

#[test]
fn goal_continuation_rechecks_the_parent_before_showing_or_opening_an_assignment() {
    use crowbar_protocol::lever::{GoalDestination, GoalLink, OpenGoalSource};
    let (tree, query, [goal, _]) = setup("goal-return-owner");
    let turn = start(&tree, &message(&goal, 1, "tasks")).unwrap();
    let tasks = tree
        .try_give_in_order("book", &["read", "review"], &[&[], &[1]], &TaskReport::Group)
        .unwrap();
    for task in tasks {
        let visit = OpenGoalSource {
            version: GOAL_VERSION,
            request: 1,
            project: query.project.clone(),
            thread: query.thread.clone(),
            goal: goal.clone(),
            revision: 1,
            link: GoalLink {
                thread: query.thread.clone(),
                turn,
                target: GoalDestination::Continuation {
                    id: task,
                    wait: false,
                    history: false,
                },
            },
        };
        assert!(tree.store.goal_source_available(&visit, &[], &[]).unwrap());
        assert!(!tree.store.goal_source_available(&visit, &[], &["book"]).unwrap());
    }
    tree.close();
}

#[test]
fn goal_continuation_a_second_hold_preserves_the_original_file_receipt_in_history() {
    for reason in ["goal-denied", "goal-folder", "goal-access"] {
        for correct in [false, true] {
            let (mut tree, query, [goal, _]) = setup("goal-held-history");
            start(&tree, &message(&goal, 1, "proof")).unwrap();
            let ready = receive(&tree, &file_wait(&tree, "proof"), 53);
            tree.end("book", &TurnState::Done);
            tree.store
                .failed_goal_wait(&ready.id, Some(reason), 22)
                .unwrap()
                .unwrap();
            let before = work(&tree, &query, 0).remove(0);
            assert!(before.observed.as_deref().unwrap().contains("53 bytes"));
            let mut change = stop(&query, &goal, 1);
            if correct {
                change.change = GoalChange::Correct {
                    goal: goal.clone(),
                    expected_revision: 1,
                    text: "Use the new edition".into(),
                    done_when: None,
                    stop_when: None,
                };
            }
            tree.store.change_goal(&change, false, GoalActor::Drawer, 23).unwrap();
            tree.reopen();
            let history = ProjectGoals {
                goal: Some(goal),
                ..query
            };
            let page = tree.store.project_goals(&history, false).unwrap();
            let original = page.goals.iter().find(|revision| revision.revision == 1).unwrap();
            let [held] = original.continuations.as_slice() else {
                panic!("one receipt")
            };
            assert_eq!(held.state, State::Held);
            assert_eq!(held.observed, before.observed, "{reason} correct={correct}");
            assert!(held.return_turn.is_none());
            tree.close();
        }
    }
}

#[test]
fn goal_continuation_a_passed_process_wait_retains_the_recorded_exit() {
    let (mut tree, query, [goal, _]) = setup("goal-held-exit");
    let source = start(&tree, &message(&goal, 1, "process")).unwrap();
    let wait = WaitRecord {
        kind: "process_exited".into(),
        spec: json!({"pid":42,"note":"Check the output."}).to_string(),
        what: "Process 42 ends".into(),
        pending: Some(json!({"event":"process_exited","process":{"pid":42,"exit_code":1}}).to_string()),
        ..proof_wait("checker")
    };
    tree.store.insert_wait_on(&wait, Some(source), &[]).unwrap();
    tree.end("book", &TurnState::Done);
    tree.store.hold_waits(Some("book"), "stop", 22).unwrap();
    tree.store.hold_wait(&wait.id, "passed", 23).unwrap();
    assert!(tree.store.lift_waits("book", 24).unwrap().is_empty());
    tree.reopen();
    let entry = work(&tree, &query, 0).remove(0);
    assert_eq!(entry.state, State::Held);
    assert_eq!(entry.observed.as_deref(), Some("Process 42 exited with code 1."));
    assert!(entry.return_turn.is_none());
    tree.close();
}

#[test]
fn goal_continuation_lifting_a_thread_hold_discards_its_old_event() {
    for lift in [true, false] {
        let (tree, query, [goal, _]) = setup("goal-new-hold");
        start(&tree, &message(&goal, 1, "proof")).unwrap();
        let ready = receive(&tree, &file_wait(&tree, "file"), 99);
        tree.end("book", &TurnState::Done);
        tree.store.hold_wait(&ready.id, "stop", 22).unwrap();
        assert!(
            work(&tree, &query, 0)[0]
                .observed
                .as_deref()
                .unwrap()
                .contains("99 bytes")
        );
        if lift {
            assert_eq!(tree.store.lift_waits("book", 23).unwrap().len(), 1);
        }
        tree.store.hold_wait(&ready.id, "goal-folder", 24).unwrap();
        let held = work(&tree, &query, 0);
        assert_eq!(held[0].state, State::Held);
        assert!(held[0].observed.is_none());
        tree.close();
    }
}

#[test]
fn goal_continuation_a_stopped_source_or_follow_up_blocks_a_late_return_after_another_message() {
    for later in [false, true] {
        let (tree, _, [goal, other]) = setup("goal-stopped-return");
        start(&tree, &message(&goal, 1, "monitor")).unwrap();
        let wait = file_wait(&tree, "proof");
        let tasks = tree
            .try_give_in_order("book", &["check", "review"], &[&[], &[1]], &TaskReport::Group)
            .unwrap();
        if later {
            tree.end("book", &TurnState::Done);
            start(&tree, &message(&goal, 1, "second")).unwrap();
        }
        tree.end("book", &TurnState::Stopped);
        tree.store.hold_waits(Some("book"), "stop", 22).unwrap();
        start(&tree, &message(&other, 1, "different")).unwrap();
        tree.store.lift_waits("book", 24).unwrap();
        tree.end("book", &TurnState::Done);
        tree.end("check", &TurnState::Done);
        let event = receive(&tree, &wait, 40);
        assert!(tree.store.begin_wait_turn(&event, "Too late", 25).is_err());
        let group = tree.group_of(&tasks[0]);
        for wake in [
            GoalWake::Group(&group),
            GoalWake::Assignment {
                group: &group,
                task: &tasks[1],
            },
        ] {
            assert_eq!(
                tree.store.goal_wake_hold("book", wake).unwrap(),
                Some("goal-interrupted")
            );
        }
        tree.close();
    }
}

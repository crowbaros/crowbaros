use super::*;

#[test]
fn goal_handoff_relay_a_wait_only_inherits_lookups_from_the_same_child_session() {
    for replaced in [false, true] {
        let (tree, _, [goal, _]) = setup("goal-child-wait");
        let mut request = message(&goal, 1, "read");
        request.goal = None;
        start(&tree, &request).unwrap();
        tree.give("book", &["reader"]);
        tree.keep_sessions();
        let ready = set_wait(&tree, "reader", "first", false);
        let note = fact(&tree, MARKER, 4);
        tree.store
            .remember_goal_notes("reader", 1, std::slice::from_ref(&note))
            .unwrap();
        tree.end("reader", &TurnState::Done);
        if replaced {
            tree.store.set_harness_session_id("reader", "another").unwrap();
        }
        let turn = tree.store.begin_wait_turn(&ready, "Check the crossing", 25).unwrap();
        assert!(tree.store.goal_inputs_visible("reader", turn, &[]).unwrap());
        tree.store.forget_note("p-book", &note.0, note.1).unwrap();
        assert_eq!(tree.store.goal_inputs_visible("reader", turn, &[]).unwrap(), replaced);
        tree.close();
    }
}

#[test]
fn goal_handoff_relay_only_wait_lookups_in_the_reused_child_session_follow_the_assignment() {
    for (replaced, forget) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
        let (tree, _, [goal, _]) = setup("goal-reused-waits");
        let mut request = message(&goal, 1, "read");
        request.goal = None;
        start(&tree, &request).unwrap();
        tree.give("book", &["reader"]);
        tree.keep_sessions();
        let notes = [
            fact(&tree, "The river is tidal", 4),
            fact(&tree, "The ford is upstream", 5),
        ];
        let waits = ["first", "second"].map(|id| set_wait(&tree, "reader", id, false));
        tree.end("reader", &TurnState::Done);
        let session = if replaced { "another" } else { "reader" };
        for (i, ready) in waits.iter().enumerate() {
            if i == 1 {
                tree.store.set_harness_session_id("reader", session).unwrap();
            }
            let turn = tree.store.begin_wait_turn(ready, "Read the atlas", 25).unwrap();
            assert!(matches!(tree.store.goal_turn("reader", turn), Ok(GoalTurn::Unscoped)));
            tree.store.remember_goal_notes("reader", turn, &notes[i..=i]).unwrap();
            assert!(tree.store.note_reader("reader", turn).unwrap().is_some());
            tree.end("reader", &TurnState::Done);
        }
        let mut next = tree.request("book", 1, &TaskReport::Each);
        next.assignments[0].continue_child = Some("reader".into());
        let mut plan = ordinary("reader", "full-access");
        if let DelegatePlan::Parent { session_id, .. } = &mut plan {
            *session_id = Some(session.into());
        }
        tree.store
            .begin_group(&next, &folder(), &[plan], admission(false, 27))
            .unwrap();
        let turn = tree.last_turn("reader");
        assert_eq!(turn, 4);
        assert!(tree.store.goal_inputs_visible("reader", turn, &[]).unwrap());
        let (note, revision) = &notes[forget];
        tree.store.forget_note("p-book", note, *revision).unwrap();
        assert_eq!(
            tree.store.goal_inputs_visible("reader", turn, &[]).unwrap(),
            replaced && forget == 0
        );
        tree.close();
    }
}

fn continued_assignment(forget_first: bool) {
    let (mut tree, _, [goal, _]) = setup("goal-nested-sources");
    let quote = "The old edition calls the brook Alder";
    let first = fact(&tree, quote, 4);
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.end("book", &TurnState::Done);
    tree.store
        .remember_goal_notes("reader", 1, std::slice::from_ref(&first))
        .unwrap();
    let below = tree.give("reader", &["indexer"]);
    tree.end("reader", &TurnState::Done);
    assert_eq!(tree.state(&task), "working");
    tree.end("indexer", &TurnState::Done);
    let (turn, returned) = tree.deliver("reader").unwrap();
    assert_eq!(returned, below);
    assert_eq!(turn, 2);
    assert_eq!(tree.summary(&task).child.unwrap().turn, turn);
    if forget_first {
        let second = fact(&tree, "The new index has three pages", 24);
        tree.store.remember_goal_notes("reader", turn, &[second]).unwrap();
        tree.store.forget_note("p-book", &first.0, first.1).unwrap();
    }
    let ready = reader_return(&tree, turn, quote);
    let report = tree.store.group_results(&ready, &[]).unwrap();
    assert_eq!(report.len(), 1);
    tree.reopen();
    let page = TaskResultPage {
        task: task.clone(),
        offset: 0,
    };
    let replay = tree.store.task_result("book", &page, &[]).unwrap().unwrap();
    for result in [&report[0], &replay] {
        assert_eq!(result.task.id, task);
        assert_eq!(result.task.child.as_ref().unwrap().turn, turn);
        if forget_first {
            withheld(result, &task, quote);
        } else {
            assert_eq!(result.answer.as_deref(), Some(quote));
        }
    }
    tree.close();
}

#[test]
fn goal_handoff_revalidation_a_continued_assignment_can_return_a_current_note_read_before_delegating() {
    continued_assignment(false);
}

#[test]
fn goal_handoff_revalidation_a_continued_assignment_cannot_replace_a_forgotten_source_with_a_later_lookup() {
    continued_assignment(true);
}

#[test]
fn goal_handoff_revalidation_a_continuation_keeps_inputs_that_its_delegate_did_not_receive() {
    let (tree, _, [goal, _]) = setup("goal-other-input");
    let note = fact(&tree, "The dam is upstream of the gates", 4);
    start(&tree, &message(&goal, 1, "check")).unwrap();
    tree.give("book", &["reader"]);
    tree.end("book", &TurnState::Done);
    let below = tree.give("reader", &["indexer"]);
    tree.store
        .remember_goal_notes("reader", 1, std::slice::from_ref(&note))
        .unwrap();
    tree.end("reader", &TurnState::Done);
    tree.end("indexer", &TurnState::Done);
    let (turn, returned) = tree.deliver("reader").unwrap();
    assert_eq!(returned, below);
    assert!(tree.store.goal_inputs_visible("reader", turn, &[]).unwrap());
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    assert!(tree.store.goal_inputs_visible("indexer", 1, &[]).unwrap());
    assert!(!tree.store.goal_inputs_visible("reader", turn, &[]).unwrap());
    assert!(tree.store.begin_goal_dispatch("reader", turn).is_err());
    tree.close();
}

#[test]
fn goal_handoff_revalidation_the_childs_history_keeps_a_quoted_brief_out_of_a_new_session() {
    let (mut tree, _, [goal, _]) = setup("goal-brief-history");
    let text = "The bridge has two spans";
    let note = fact(&tree, text, 4);
    let source = start(&tree, &message(&goal, 1, "check")).unwrap();
    tree.store
        .remember_goal_notes("book", source, std::slice::from_ref(&note))
        .unwrap();
    let mut request = tree.request("book", 1, &TaskReport::Each);
    request.assignments[0].brief = text.into();
    tree.store
        .begin_group(
            &request,
            &folder(),
            &[ordinary("reader", "full-access")],
            admission(true, 12),
        )
        .unwrap();
    tree.end("book", &TurnState::Done);
    tree.end("reader", &TurnState::Done);
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    tree.reopen();
    let original = tree.store.get_thread("reader").unwrap().unwrap();
    assert!(original.turns[0].message.contains(text));
    let handoff = tree.store.history_for_handoff("reader").unwrap().unwrap();
    assert!(handoff.turns[0].message.is_empty());
    tree.close();
}

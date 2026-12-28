use super::*;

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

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
    assert_eq!(
        tree.store
            .conn
            .execute(
                "UPDATE turns SET answer=?1 WHERE thread_id='reader' AND state='working'",
                [quote],
            )
            .unwrap(),
        1
    );
    tree.end_turn("reader", &TurnState::Done);
    let ready = tree
        .store
        .finish_task("reader", turn, 25)
        .unwrap()
        .finished()
        .unwrap()
        .ready
        .unwrap();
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

use super::*;
use crowbar_protocol::lever::RESULT_EXCERPT_BYTES;

fn interrupted_move(after_command: bool, state: TurnState, prompted: bool, incomplete: bool) {
    let (mut tree, _, [goal, _]) = setup("goal-deferred-end");
    start(&tree, &message(&goal, 1, "initial")).unwrap();
    let ready = wait(&tree, "book", "check");
    let wake = GoalWake::Wait(&ready.id);
    tree.end("book", &TurnState::Done);
    let command = begin_move_with_message(&tree, &goal, "second", true, "/custom");
    let mut choice = message(&goal, 1, "first");
    choice.goal = None;
    let turn = if after_command {
        tree.store.prompt_sent("book", command).unwrap();
        tree.end("book", &TurnState::Done);
        start(&tree, &choice).unwrap()
    } else {
        command
    };
    assert_eq!(tree.store.poll_goal_wake("book", wake).unwrap(), Poll::Pending);
    if prompted {
        tree.store.prompt_sent("book", turn).unwrap();
    }
    if incomplete {
        tree.store.mark_turn_incomplete("book", turn).unwrap();
    }
    if state != TurnState::Interrupted {
        tree.end("book", &state);
    }
    tree.reopen();
    assert_eq!(
        tree.store.poll_goal_wake("book", wake).unwrap(),
        Poll::Ready(Some("goal-access"))
    );
    assert!(tree.store.thread_meta("book").unwrap().unwrap().needs_handoff);
    assert_eq!(tree.store.deferred_goal_move_matches("book").unwrap(), None);
    tree.store
        .conn
        .execute("UPDATE threads SET model='replacement' WHERE id='book'", [])
        .unwrap();
    choice.key = Some("next".into());
    let next = start(&tree, &choice).unwrap();
    tree.store.deliver_goal_handoff("book", next).unwrap();
    tree.store.prompt_sent("book", next).unwrap();
    tree.store.clear_needs_handoff("book").unwrap();
    tree.end("book", &TurnState::Done);
    assert_eq!(
        tree.text("SELECT instance FROM goal_recipients WHERE wait_id=?1", "check"),
        "desk"
    );
    assert!(tree.store.begin_wait_turn(&ready, "Check", 31).is_err());
    tree.close();
}

#[test]
fn goal_handoff_recovery_an_unsuccessful_slash_command_releases_the_selection_but_keeps_the_account() {
    for state in [TurnState::Failed, TurnState::Stopped, TurnState::Interrupted] {
        interrupted_move(false, state, true, false);
    }
    interrupted_move(false, TurnState::Done, false, false);
    interrupted_move(false, TurnState::Done, true, true);
}

#[test]
fn goal_handoff_recovery_a_turn_ending_before_delivery_cannot_keep_a_slash_move_pending() {
    for state in [
        TurnState::Failed,
        TurnState::Stopped,
        TurnState::Interrupted,
        TurnState::Done,
    ] {
        interrupted_move(true, state, false, false);
    }
}

fn fact(tree: &Tree, text: &str, time: i64) -> (String, u64) {
    let draft = NoteDraft {
        kind: NoteKind::Fact,
        text: text.into(),
        source: None,
    };
    let note = tree.store.add_note("p-book", draft, false, time).unwrap();
    (note.id, note.revision)
}

fn finish_reader(tree: &Tree, text: &str) -> TaskResult {
    tree.store
        .conn
        .execute(
            "UPDATE turns SET answer=?1 WHERE thread_id='reader' AND turn_number=1",
            [text],
        )
        .unwrap();
    tree.end_turn("reader", &TurnState::Done);
    let ended = tree.store.finish_task("reader", 1, 21).unwrap().finished().unwrap();
    let mut report = tree.store.group_results(&ended.ready.unwrap()).unwrap();
    assert_eq!(report.len(), 1);
    report.pop().unwrap()
}

fn withheld(result: &TaskResult, task: &str, text: &str) {
    assert_eq!(result.task.id, task);
    assert!(result.answer.is_none() && result.partial.is_none());
    assert!(result.task.excerpt.is_none() && result.next_task_result.is_none());
    assert!(
        result
            .note
            .as_deref()
            .is_some_and(|note| note.to_lowercase().contains("note"))
    );
    assert!(!serde_json::to_string(result).unwrap().contains(text));
}

fn independent_reader(promote_first: bool) {
    let (mut tree, query, [goal, _]) = setup("goal-detached-lookup");
    let text = "The atlas identifies a crossing by the mill";
    let note = fact(&tree, text, 4);
    start(&tree, &message(&goal, 1, "map")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.end("book", &TurnState::Done);
    let promote = || assert!(!tree.store.promote("reader", &task).unwrap().is_empty());
    if promote_first {
        promote();
    }
    tree.store
        .remember_goal_notes("reader", 1, std::slice::from_ref(&note))
        .unwrap();
    if !promote_first {
        promote();
    }
    assert!(matches!(tree.store.goal_turn("reader", 1), Ok(GoalTurn::Unscoped)));
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    let report = finish_reader(&tree, text);
    tree.reopen();
    let page = tree.store.project_goals(&query, false).unwrap();
    assert!(page.status[&goal].evidence.is_empty());
    let result = tree
        .store
        .task_result(
            "book",
            &TaskResultPage {
                task: task.clone(),
                offset: 0,
            },
        )
        .unwrap()
        .unwrap();
    withheld(&report, &task, text);
    withheld(&result, &task, text);
    assert_eq!(
        tree.text(
            "SELECT answer FROM turns WHERE thread_id=?1 AND turn_number=1",
            "reader"
        ),
        text
    );
    tree.close();
}

#[test]
fn goal_handoff_recovery_a_note_read_after_promotion_still_belongs_to_the_assigned_turn() {
    independent_reader(true);
}

#[test]
fn goal_handoff_recovery_promotion_while_working_keeps_track_of_an_earlier_lookup() {
    independent_reader(false);
}

#[test]
fn goal_handoff_recovery_every_page_of_a_readable_answer_is_available_only_while_the_source_is_current() {
    let (mut tree, _, [goal, _]) = setup("goal-result-pages");
    let note = fact(&tree, "Atlas of the northern woods", 4);
    start(&tree, &message(&goal, 1, "map")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.end("book", &TurnState::Done);
    tree.store
        .remember_goal_notes("reader", 1, std::slice::from_ref(&note))
        .unwrap();
    let answer = format!("{}See the atlas", "A".repeat(RESULT_EXCERPT_BYTES));
    let report = finish_reader(&tree, &answer);
    tree.reopen();
    let first = TaskResultPage { task, offset: 0 };
    let read = |page| tree.store.task_result("book", page).unwrap().unwrap();
    let start = read(&first);
    assert_eq!(report.answer, start.answer);
    assert!(start.truncated);
    let next = start.next_task_result.unwrap();
    assert_eq!(next.offset as usize, RESULT_EXCERPT_BYTES);
    let end = read(&next);
    assert_eq!(start.answer.unwrap() + &end.answer.unwrap(), answer);
    assert!(!end.truncated && end.next_task_result.is_none());
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    for page in [&first, &next] {
        let withheld = read(page);
        assert!(withheld.answer.is_none() && withheld.partial.is_none());
        assert!(withheld.next_task_result.is_none() && withheld.note.is_some());
    }
    tree.close();
}

#[test]
fn goal_handoff_recovery_evicted_sources_prevent_returning_an_answer_that_cannot_be_checked() {
    let (mut tree, _, [goal, _]) = setup("goal-reader-many-notes");
    start(&tree, &message(&goal, 1, "map")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.end("book", &TurnState::Done);
    let notes: Vec<_> = (1..=6).map(|i| fact(&tree, &format!("Atlas {i}"), i)).collect();
    for note in &notes {
        tree.store
            .remember_goal_notes("reader", 1, std::slice::from_ref(note))
            .unwrap();
    }
    let report = finish_reader(&tree, "Atlas 1");
    tree.reopen();
    let first = TaskResultPage { task, offset: 0 };
    let result = tree.store.task_result("book", &first).unwrap().unwrap();
    withheld(&report, &first.task, "Atlas 1");
    withheld(&result, &first.task, "Atlas 1");
    tree.close();
}

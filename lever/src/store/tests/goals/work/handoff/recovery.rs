use super::*;
use crowbar_protocol::lever::RESULT_EXCERPT_BYTES;

mod continued;
mod history;
mod messages;
mod snapshots;

const MARKER: &str = "Atlas shows a stepping stone at Maple Bend";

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
    assert_eq!(tree.store.poll_goal_wake("book", wake, &[]).unwrap(), Poll::Pending);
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
        tree.store.poll_goal_wake("book", wake, &[]).unwrap(),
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

fn reader_return(tree: &Tree, turn: u64, text: &str) -> crate::store::TaskReturn {
    assert_eq!(
        tree.store
            .conn
            .execute(
                "UPDATE turns SET answer=?1 WHERE thread_id='reader' AND turn_number=?2 AND state='working'",
                params![text, turn as i64],
            )
            .unwrap(),
        1
    );
    tree.end_turn("reader", &TurnState::Done);
    tree.store
        .finish_task("reader", turn, 25)
        .unwrap()
        .finished()
        .unwrap()
        .ready
        .unwrap()
}

fn finish_reader(tree: &Tree, text: &str) -> TaskResult {
    let ready = reader_return(tree, 1, text);
    let mut report = tree.store.group_results(&ready, &[]).unwrap();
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
            &[],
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
    let read = |page| tree.store.task_result("book", page, &[]).unwrap().unwrap();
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

fn many_note_sources(count: usize, page_size: usize) {
    let (mut tree, _, [goal, _]) = setup("goal-reader-many-notes");
    start(&tree, &message(&goal, 1, "map")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.end("book", &TurnState::Done);
    let notes: Vec<_> = (1..=count)
        .map(|i| fact(&tree, &format!("Atlas {i}"), i as i64))
        .collect();
    for page in notes.chunks(page_size) {
        tree.store.remember_goal_notes("reader", 1, page).unwrap();
    }
    let source = &notes[page_size - 1];
    let text = format!("Atlas {page_size}");
    let ready = reader_return(&tree, 1, &text);
    let first = TaskResultPage { task, offset: 0 };
    let read = || {
        let mut report = tree.store.group_results(&ready, &[]).unwrap();
        assert_eq!(report.len(), 1);
        let result = tree.store.task_result("book", &first, &[]).unwrap().unwrap();
        [report.pop().unwrap(), result]
    };
    for result in read() {
        assert_eq!(result.answer.as_deref(), Some(text.as_str()));
    }
    tree.store.forget_note("p-book", &source.0, source.1).unwrap();
    for result in read() {
        withheld(&result, &first.task, &text);
    }
    tree.reopen();
    let result = tree.store.task_result("book", &first, &[]).unwrap().unwrap();
    withheld(&result, &first.task, &text);
    tree.close();
}

#[test]
fn goal_handoff_revalidation_six_separate_lookups_keep_the_earliest_source_until_it_is_forgotten() {
    many_note_sources(6, 1);
}

#[test]
fn goal_handoff_revalidation_the_last_note_of_the_first_page_still_matters_after_reading_a_full_project() {
    many_note_sources(crowbar_protocol::lever::MAX_PROJECT_NOTES, 40);
}

pub(super) fn planned_wait(text: &str) -> WaitRecord {
    WaitRecord {
        id: "check".into(),
        thread_id: "book".into(),
        kind: "notification_arrived".into(),
        spec: serde_json::json!({"note": text}).to_string(),
        what: "A notification arrives".into(),
        repeat: true,
        held: None,
        held_at: None,
        lifted_at: None,
        next_at: None,
        pending: Some("{}".into()),
        fired: Vec::new(),
        turns: 0,
        created_at: 12,
    }
}

#[test]
fn goal_handoff_revalidation_a_dispatch_hold_cannot_publish_a_plan_after_losing_history_access() {
    let (mut tree, _, [goal, _]) = setup("goal-plan-hidden-at-dispatch");
    let text = "Meet at the north entrance";
    let note = fact(&tree, text, 4);
    let turn = start(&tree, &message(&goal, 1, "check")).unwrap();
    tree.store.remember_goal_notes("book", turn, &[note]).unwrap();
    let planned = planned_wait(text);
    tree.store.insert_wait_on(&planned, Some(turn), &[]).unwrap();
    tree.end("book", &TurnState::Done);
    assert!(!tree.store.wait_plan_visible("book", &planned.id, &["book"]).unwrap());
    let held = tree
        .store
        .failed_goal_wait(&planned.id, Some("goal-note"), 24)
        .unwrap()
        .unwrap();
    assert_eq!(held.held.as_deref(), Some("goal-note"));
    assert!(!held.spec.contains(text));
    tree.reopen();
    assert!(
        !tree
            .text("SELECT spec FROM waits WHERE id=?1", &planned.id)
            .contains(text)
    );
    assert!(!tree.store.wait_plan_visible("book", &planned.id, &[]).unwrap());
    assert!(tree.store.lift_waits("book", 31).unwrap().is_empty());
    tree.close();
}

#[test]
fn goal_handoff_recovery_a_claimed_wait_rechecks_its_plan_before_dispatch_and_history() {
    let (mut tree, _, [goal, _]) = setup("goal-plan-at-dispatch");
    let text = "Use the two gates at the mill";
    let note = fact(&tree, text, 4);
    let source = start(&tree, &message(&goal, 1, "plan")).unwrap();
    tree.store
        .remember_goal_notes("book", source, std::slice::from_ref(&note))
        .unwrap();
    let planned = planned_wait(text);
    tree.store.insert_wait_on(&planned, Some(source), &[]).unwrap();
    tree.end("book", &TurnState::Done);
    let turn = tree.store.begin_wait_turn(&planned, text, 23).unwrap();
    assert!(tree.store.goal_inputs_visible("book", turn, &[]).unwrap());
    assert_eq!(tree.store.goal_wake_hold("book", GoalWake::Turn(turn)).unwrap(), None);
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    assert_eq!(
        tree.store.goal_wake_hold("book", GoalWake::Turn(turn)).unwrap(),
        Some("goal-note")
    );
    assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
    assert!(!tree.text("SELECT spec FROM waits WHERE id=?1", "check").contains(text));
    assert_eq!(
        tree.text(
            "SELECT coalesce(wake_note,'') FROM goal_turns WHERE wake_wait=?1",
            "check"
        ),
        ""
    );
    tree.reopen();
    let original = tree.store.get_thread("book").unwrap().unwrap();
    assert_eq!(original.turns.last().unwrap().message, text);
    let history = tree.store.history_for_handoff("book").unwrap().unwrap();
    assert_eq!(history.turns.len(), original.turns.len());
    assert!(history.turns.last().unwrap().message.is_empty());
    assert_eq!(
        history.turns.iter().find(|row| row.turn == source).unwrap().message,
        "Read the chapter"
    );
    tree.close();
}

#[test]
fn goal_handoff_recovery_a_claimed_report_still_requires_the_original_passage() {
    let (tree, _, [goal, _]) = setup("goal-report-at-dispatch");
    begin_thread(&tree.store, "t-source", "Source");
    tree.end("t-source", &TurnState::Done);
    tree.store
        .conn
        .execute(
            "UPDATE threads SET project_id='p-book',project_state='chosen' WHERE id='t-source'",
            [],
        )
        .unwrap();
    let text = "Read the first map at the south gate";
    let draft = NoteDraft {
        kind: NoteKind::Fact,
        text: text.into(),
        source: message_link(
            "t-source",
            ForkPoint {
                turn: 1,
                message: ForkMessage::Message,
            },
        ),
    };
    assert!(draft.source.is_some());
    let note = tree.store.add_note("p-book", draft, false, 4).unwrap();
    start(&tree, &message(&goal, 1, "read")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.end("book", &TurnState::Done);
    tree.store
        .remember_goal_notes("reader", 1, &[(note.id, note.revision)])
        .unwrap();
    let report = finish_reader(&tree, text);
    assert_eq!(report.answer.as_deref(), Some(text));
    let page = TaskResultPage {
        task: task.clone(),
        offset: 0,
    };
    let pending = tree.store.task_result("book", &page, &["t-source"]).unwrap().unwrap();
    withheld(&pending, &task, text);
    let (turn, claimed) = tree.deliver("book").unwrap();
    assert_eq!(claimed.as_slice(), std::slice::from_ref(&task));
    assert!(tree.store.goal_inputs_visible("book", turn, &[]).unwrap());
    assert!(!tree.store.goal_inputs_visible("book", turn, &["t-source"]).unwrap());
    tree.store.delete_thread("t-source", 25).unwrap();
    assert_eq!(
        tree.store.goal_wake_hold("book", GoalWake::Turn(turn)).unwrap(),
        Some("goal-note")
    );
    assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
    assert!(tree.deliver("book").is_none());
    let replay = tree.store.task_result("book", &page, &[]).unwrap().unwrap();
    withheld(&replay, &task, text);
    tree.close();
}

#[test]
fn goal_handoff_recovery_rereading_a_correction_does_not_authorize_the_superseded_text() {
    let (tree, _, [goal, _]) = setup("goal-correct-and-reread");
    let text = "The hall has two doors";
    let original = fact(&tree, text, 4);
    start(&tree, &message(&goal, 1, "read")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.end("book", &TurnState::Done);
    tree.store
        .remember_goal_notes("reader", 1, std::slice::from_ref(&original))
        .unwrap();
    let changed = tree
        .store
        .correct_note(
            "p-book",
            &original.0,
            Some(original.1),
            NoteDraft {
                kind: NoteKind::Fact,
                text: "The hall has one door".into(),
                source: None,
            },
            20,
        )
        .unwrap();
    tree.store
        .remember_goal_notes("reader", 1, &[(changed.id, changed.revision)])
        .unwrap();
    withheld(&finish_reader(&tree, text), &task, text);
    tree.close();
}

#[test]
fn goal_handoff_recovery_side_and_fork_handoffs_keep_instructions_without_replaying_note_answers() {
    use crowbar_protocol::lever::{AskSide, ForkThread, SideSource};

    let (tree, _, [goal, _]) = setup("goal-derived-history");
    let text = "The contract specifies alder for the doors";
    let note = fact(&tree, text, 4);
    let turn = start(&tree, &message(&goal, 1, "read")).unwrap();
    tree.store
        .remember_goal_notes("book", turn, std::slice::from_ref(&note))
        .unwrap();
    tree.store
        .conn
        .execute(
            "UPDATE turns SET answer=?1 WHERE thread_id='book' AND state='working'",
            [text],
        )
        .unwrap();
    tree.end("book", &TurnState::Done);
    tree.store
        .conn
        .execute(
            "UPDATE threads SET harness_session_id='book-session',session_instance=harness_instance,
          model='example',effort='high' WHERE id='book'",
            [],
        )
        .unwrap();
    let request = AskSide {
        source: SideSource {
            thread: "book".into(),
            cwd: "/tmp".into(),
            instance: "desk".into(),
            project: Some("p-book".into()),
            model: "example".into(),
            effort: "high".into(),
        },
        text: "A separate question".into(),
        has_quotes: false,
        draft_key: "e".repeat(32),
    };
    let side = SideStart {
        request: &request,
        child: "t-aside",
        parent_turn: turn,
        title: "A separate question",
        mode: "ask-first",
        copy: None,
    };
    let side_turn = tree.store.begin_side(&side, 24).unwrap();
    assert!(tree.store.agent_history_access("t-aside", "book").unwrap().is_some());
    assert!(tree.store.agent_history_access("book", "t-aside").unwrap().is_none());
    tree.store
        .remember_goal_notes("t-aside", side_turn, std::slice::from_ref(&note))
        .unwrap();
    assert!(tree.store.note_reader("t-aside", side_turn).unwrap().is_some());
    assert!(tree.store.goal_inputs_visible("t-aside", side_turn, &[]).unwrap());
    assert!(
        !tree
            .store
            .goal_inputs_visible("t-aside", side_turn, &["t-aside"])
            .unwrap()
    );
    let private = NoteDraft {
        kind: NoteKind::Fact,
        text: "Private discussion".into(),
        source: Some(format!("crowbar-thread://t-aside#turn-{side_turn}")),
    };
    assert!(tree.store.add_note("p-book", private, false, 24).is_err());
    let (fork, _) = tree
        .store
        .fork_thread(
            &ForkThread {
                thread: "book".into(),
                key: "a".repeat(32),
                point: None,
                before: false,
            },
            25,
        )
        .unwrap();
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    assert!(!tree.store.goal_inputs_visible("t-aside", side_turn, &[]).unwrap());
    let beside = tree.store.side_history_for("t-aside").unwrap().unwrap();
    assert!(beside.contains("Read the chapter"));
    assert!(!beside.contains(text));
    for thread in ["book", fork.as_str()] {
        let record = tree.store.get_thread(thread).unwrap().unwrap();
        assert_eq!(record.turns.last().unwrap().answer, text);
        let replay = tree.store.history_for_handoff(thread).unwrap().unwrap();
        let last = replay.turns.last().unwrap();
        assert_eq!(last.message, "Read the chapter");
        assert!(last.answer.is_empty());
    }
    tree.close();
}

use super::*;
use crowbar_protocol::lever::{
    ForkMessage, ForkPoint, GoalDestination, GoalEvidenceState as State, GoalLink, NoteDraft, NoteKind, OpenGoalSource,
    message_link,
};
use std::task::Poll;

mod recovery;

#[test]
fn goal_handoff_limits_work_to_open_goals_and_prioritizes_the_chosen_goal_across_pages() {
    let (tree, query, [chosen, second]) = setup("goal-account-pages");
    for i in 3..=36 {
        tree.store
            .change_goal(
                &request(&query, i, add(&format!("Review {i}"))),
                true,
                GoalActor::Drawer,
                i as i64,
            )
            .unwrap();
    }
    let finish = request(
        &query,
        37,
        GoalChange::Finish {
            goal: second,
            expected_revision: 1,
        },
    );
    tree.store.change_goal(&finish, true, GoalActor::Terminal, 37).unwrap();
    start(&tree, &message(&chosen, 1, "focus")).unwrap();
    let page = tree.store.goal_page(&query, false, &[], &[], Some(3)).unwrap();
    assert_eq!(page.goals.len(), 3);
    assert_eq!(page.goals[0].goal, chosen);
    assert_eq!(page.goals[1].text, "Review 36");
    assert_eq!(page.goals[2].text, "Review 35");
    assert_eq!(page.status.len(), 3);
    assert!(
        page.goals
            .iter()
            .all(|g| g.state == GoalState::Open && page.status.contains_key(&g.goal))
    );
    assert!(page.next.is_some());
    let ordinary = tree.store.project_goals(&query, false).unwrap();
    assert_eq!(ordinary.goals.len(), 32);
    assert_eq!(ordinary.goals[1].state, GoalState::Finished);
    tree.close();
}

fn select_move(tree: &Tree, target: &str) -> ThreadMeta {
    let before = tree.store.thread_meta("book").unwrap().unwrap();
    let update = PendingMoveUpdate {
        target_instance: target,
        target_harness_name: "Reviewer",
        target_model: Some("review"),
        target_mode: &before.mode,
        target_effort: None,
        mode_tightened: false,
        mode_named: true,
        task_handoff: true,
        pre_move_harness_name: Some(&before.harness_name),
        pre_move_kind: None,
        pre_move_accent: None,
        pre_move_model: before.model.as_deref(),
        pre_move_mode: Some(&before.mode),
        pre_move_effort: None,
    };
    tree.store.set_pending_move_target("book", &update, 10).unwrap();
    before
}

fn begin_move(tree: &Tree, goal: &str, target: &str, verified: bool) -> u64 {
    begin_move_with_message(tree, goal, target, verified, "Read the chapter")
}

fn begin_move_with_message(tree: &Tree, goal: &str, target: &str, verified: bool, text: &str) -> u64 {
    let before = select_move(tree, target);
    let mut choice = message(goal, 1, target);
    choice.goal = None;
    let turn = tree
        .store
        .begin_turn_with_attachments(
            "book",
            None,
            text,
            None,
            TurnAttachments {
                from_person: true,
                conversation: Some(&choice),
                ..Default::default()
            },
            6,
        )
        .unwrap();
    let commit = CommitThreadMove {
        new_instance: target,
        new_harness_name: "Reviewer",
        new_continuation_key: None,
        new_session_id: target,
        retire_old_session: None,
        handoff: Some((HandoffKind::Harness, Some(&before.harness_name))),
        move_record: NewThreadMove {
            turn_number: turn,
            from_instance: &before.harness_instance,
            from_harness_name: &before.harness_name,
            from_kind: None,
            from_accent: None,
            from_model: before.model.as_deref(),
            to_instance: target,
            to_harness_name: "Reviewer",
            to_kind: None,
            to_accent: None,
            to_model: Some("review"),
            mode_changed_to: None,
            continued_session: false,
            failed: false,
            error: None,
        },
    };
    let delivery = if crate::handoff::is_harness_slash_command(text) {
        crate::store::GoalDelivery::Deferred
    } else {
        crate::store::GoalDelivery::ThisTurn
    };
    tree.store
        .commit_move_with_access("book", &commit, None, verified.then_some(delivery), 11)
        .unwrap();
    turn
}

#[test]
fn goal_handoff_deferred_waits_survive_restart_but_no_drift_or_interruption() {
    for (mode, model, session, interrupted) in [
        (STARTING_MODE, "review", "second", false),
        (STARTING_MODE, "unselected", "second", false),
        ("full-access", "review", "second", false),
        (STARTING_MODE, "review", "different", false),
        (STARTING_MODE, "review", "second", true),
    ] {
        let same_choice = mode == STARTING_MODE && model == "review";
        let drift = !same_choice || session != "second";
        let follows = !drift && !interrupted;
        let (mut tree, _, [first, _]) = setup("goal-deferred-wait");
        start(&tree, &message(&first, 1, "initial")).unwrap();
        let ready = wait(&tree, "book", "check");
        let wake = GoalWake::Wait(&ready.id);
        tree.end("book", &TurnState::Done);
        let command = begin_move_with_message(&tree, &first, "second", true, "/custom");
        tree.store.prompt_sent("book", command).unwrap();
        tree.end("book", &TurnState::Done);
        tree.reopen();
        assert_eq!(tree.store.poll_goal_wake("book", wake, &[]).unwrap(), Poll::Pending);
        assert_eq!(tree.store.deferred_goal_move_matches("book").unwrap(), Some(true));
        if drift {
            let set = |values| {
                tree.store
                    .conn
                    .execute(
                        "UPDATE threads SET mode=?1,model=?2,harness_session_id=?3 WHERE id='book'",
                        values,
                    )
                    .unwrap()
            };
            set([mode, model, session]);
            assert_eq!(
                tree.store.poll_goal_wake("book", wake, &[]).unwrap(),
                Poll::Ready(Some("goal-access"))
            );
            assert_eq!(
                tree.store.deferred_goal_move_matches("book").unwrap(),
                Some(same_choice)
            );
            set([STARTING_MODE, "review", "second"]);
        }
        let mut choice = message(&first, 1, "ordinary");
        choice.goal = None;
        let turn = start(&tree, &choice).unwrap();
        tree.store.deliver_goal_handoff("book", turn).unwrap();
        tree.store.prompt_sent("book", turn).unwrap();
        tree.store.clear_needs_handoff("book").unwrap();
        if interrupted {
            tree.reopen();
            choice.key = Some("later".into());
            start(&tree, &choice).unwrap();
        }
        tree.end("book", &TurnState::Done);
        assert_eq!(tree.store.deferred_goal_move_matches("book").unwrap(), None);
        assert_eq!(
            tree.text("SELECT instance FROM goal_recipients WHERE wait_id=?1", "check"),
            if follows { "second" } else { "desk" }
        );
        assert_eq!(
            tree.text("SELECT instance FROM goal_wakes WHERE wait_id=?1", "check"),
            "desk"
        );
        assert_eq!(tree.store.begin_wait_turn(&ready, "Check", 22).is_ok(), follows);
        tree.close();
    }
}

#[test]
fn goal_handoff_only_defers_the_return_and_next_assignment_of_a_selected_goal_move() {
    for linked in [false, true] {
        let (tree, _, [first, _]) = setup("goal-move-choice");
        let mut send = message(&first, 1, "work");
        if !linked {
            send.goal = None;
        }
        start(&tree, &send).unwrap();
        let tasks = tree
            .try_give_in_order("book", &["check", "review"], &[&[], &[1]], &TaskReport::Group)
            .unwrap();
        tree.end("book", &TurnState::Done);
        tree.end("check", &TurnState::Done);
        let group = tree.group_of(&tasks[0]);
        let wakes = [
            GoalWake::Report(&group),
            GoalWake::Assignment {
                group: &group,
                task: &tasks[1],
            },
        ];
        let hold = linked.then_some("goal-access");
        tree.store
            .conn
            .execute("UPDATE threads SET harness_instance='other' WHERE id='book'", [])
            .unwrap();
        for wake in wakes {
            assert_eq!(tree.store.poll_goal_wake("book", wake, &[]).unwrap(), Poll::Ready(hold));
        }
        tree.store
            .conn
            .execute("UPDATE threads SET harness_instance='desk' WHERE id='book'", [])
            .unwrap();
        select_move(&tree, "other");
        for wake in wakes {
            assert_eq!(tree.store.goal_wake_hold("book", wake).unwrap(), hold);
            let expected = if linked { Poll::Pending } else { Poll::Ready(None) };
            assert_eq!(tree.store.poll_goal_wake("book", wake, &[]).unwrap(), expected);
        }
        tree.close();
    }
}

#[test]
fn goal_handoff_only_a_verified_successful_message_can_redirect_a_live_wait() {
    for (end, verified, prompted, drift, expected) in [
        (TurnState::Done, true, true, false, true),
        (TurnState::Done, false, true, false, false),
        (TurnState::Done, true, false, false, false),
        (TurnState::Done, true, true, true, false),
        (TurnState::Stopped, true, true, false, false),
        (TurnState::Failed, true, true, false, false),
        (TurnState::Interrupted, true, true, false, false),
    ] {
        let (mut tree, _, [first, _]) = setup("goal-move-wait");
        start(&tree, &message(&first, 1, "initial")).unwrap();
        let ready = wait(&tree, "book", "check");
        let held = wait(&tree, "book", "held");
        tree.store
            .failed_goal_wait(&held.id, Some("goal-denied"), 8)
            .unwrap()
            .unwrap();
        tree.end("book", &TurnState::Done);
        if drift {
            tree.store
                .conn
                .execute("UPDATE threads SET model='unexpected' WHERE id='book'", [])
                .unwrap();
        }
        let turn = begin_move(&tree, &first, "second", verified);
        let wake = GoalWake::Wait(&ready.id);
        assert_eq!(
            tree.store.poll_goal_wake("book", wake, &[]).unwrap().is_pending(),
            verified && !drift
        );
        assert_eq!(tree.store.goal_wake_hold("book", wake).unwrap(), Some("goal-access"));
        assert_eq!(
            tree.store
                .poll_goal_wake("book", GoalWake::Wait(&held.id), &[])
                .unwrap(),
            Poll::Ready(Some("goal-access"))
        );
        if prompted {
            tree.store.prompt_sent("book", turn).unwrap();
        }
        if end == TurnState::Interrupted {
            tree.reopen();
        } else {
            tree.end("book", &end);
        }
        assert!(tree.store.poll_goal_wake("book", wake, &[]).unwrap().is_ready());
        let recipient = |id| tree.text("SELECT instance FROM goal_recipients WHERE wait_id=?1", id);
        assert_eq!(recipient("check"), if expected { "second" } else { "desk" });
        assert_eq!(recipient("held"), "desk");
        assert_eq!(
            tree.text("SELECT instance FROM goal_wakes WHERE wait_id=?1", "check"),
            "desk"
        );
        assert_eq!(
            tree.store.wait("held").unwrap().unwrap().held.as_deref(),
            Some("goal-denied")
        );
        assert!(tree.store.begin_wait_turn(&held, "Refused", 19).is_err());
        if expected {
            let turn = begin_move(&tree, &first, "third", true);
            tree.store.prompt_sent("book", turn).unwrap();
            tree.end("book", &TurnState::Done);
            tree.reopen();
            assert_eq!(
                tree.text("SELECT instance FROM goal_recipients WHERE wait_id=?1", "check"),
                "third"
            );
            assert_eq!(
                tree.text("SELECT instance FROM goal_wakes WHERE wait_id=?1", "check"),
                "desk"
            );
        }
        assert_eq!(tree.store.begin_wait_turn(&ready, "Check", 22).is_ok(), expected);
        tree.close();
    }
}

#[test]
fn goal_handoff_a_restart_during_a_partial_group_keeps_the_original_hold_and_assignment() {
    let (mut tree, query, [first, _]) = setup("goal-move-after-interruption");
    start(&tree, &message(&first, 1, "work")).unwrap();
    let tasks = tree
        .try_give("book", &["complete", "unfinished"], &TaskReport::Group)
        .unwrap();
    tree.end("book", &TurnState::Done);
    tree.end("complete", &TurnState::Done);
    tree.reopen();
    let group = tree.group_of(&tasks[0]);
    let before = tree.rows();
    assert_eq!(tree.delivery(&tasks[0]), "held");
    assert_eq!(tree.state(&tasks[1]), "interrupted");
    let turn = begin_move(&tree, &first, "second", true);
    tree.store.prompt_sent("book", turn).unwrap();
    tree.end("book", &TurnState::Done);
    assert_eq!(tree.rows(), before);
    assert_eq!(
        tree.text("SELECT instance FROM goal_recipients WHERE group_id=?1", &group),
        "desk"
    );
    assert_eq!(
        tree.store.goal_wake_hold("book", GoalWake::Group(&group)).unwrap(),
        Some("goal-access")
    );
    assert!(tree.deliver("book").is_none());
    let page = tree.store.project_goals(&query, false).unwrap();
    assert_eq!(page.status[&first].tasks.len(), 2);
    assert!(page.goals[0].continuations.iter().all(|row| row.return_turn.is_none()));
    tree.close();
}

#[test]
fn goal_handoff_detaching_a_reader_cannot_restore_the_assigned_answer_preview() {
    let (mut tree, query, [goal, _]) = setup("goal-independent-reader");
    let text = "Trail by the old mill";
    let note = tree
        .store
        .add_note(
            "p-book",
            NoteDraft {
                kind: NoteKind::Fact,
                text: text.into(),
                source: None,
            },
            false,
            4,
        )
        .unwrap();
    start(&tree, &message(&goal, 1, "map")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    tree.store
        .remember_goal_notes("reader", 1, &[(note.id.clone(), note.revision)])
        .unwrap();
    tree.store
        .conn
        .execute(
            "UPDATE turns SET answer=?1 WHERE thread_id='reader' AND turn_number=1",
            [text],
        )
        .unwrap();
    tree.end("book", &TurnState::Done);
    tree.end("reader", &TurnState::Done);
    assert_eq!(
        tree.store.project_goals(&query, false).unwrap().status[&goal].evidence[0]
            .note
            .as_ref(),
        Some(&note.id)
    );
    tree.store.forget_note("p-book", &note.id, note.revision).unwrap();
    assert!(!tree.store.promote("reader", &task).unwrap().is_empty());
    tree.reopen();
    assert!(matches!(tree.store.goal_turn("reader", 1), Ok(GoalTurn::Unscoped)));
    let result = tree
        .store
        .task_result("book", &TaskResultPage { task, offset: 0 }, &[])
        .unwrap()
        .unwrap();
    assert!(result.answer.is_none() && result.partial.is_none());
    assert!(result.task.excerpt.is_none() && result.next_task_result.is_none());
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
fn goal_handoff_omits_the_existence_of_earlier_note_lookups() {
    let (tree, query, [first, _]) = setup("goal-private-lookup-count");
    let turn = start(&tree, &message(&first, 1, "read")).unwrap();
    let sources = (1..=6)
        .map(|id| {
            let draft = NoteDraft {
                kind: NoteKind::Fact,
                text: format!("Entry {id}"),
                source: None,
            };
            let note = tree.store.add_note("p-book", draft, false, id).unwrap();
            (note.id, note.revision)
        })
        .collect::<Vec<_>>();
    tree.store.remember_goal_notes("book", turn, &sources).unwrap();
    tree.end("book", &TurnState::Done);
    let page = tree.store.project_goals(&query, false).unwrap();
    assert_eq!(page.status[&first].evidence.len(), 4);
    assert!(page.status[&first].earlier_evidence);
    let account = tree.store.goal_page(&query, false, &[], &[], Some(8)).unwrap();
    assert!(account.status[&first].evidence.is_empty());
    assert!(!account.status[&first].earlier_evidence);
    tree.close();
}

#[test]
fn goal_handoff_note_links_follow_current_history_access_and_survive_only_as_observations() {
    let (mut tree, query, [first, other]) = setup("goal-source-visibility");
    begin_thread(&tree.store, "t-source", "Source");
    tree.end("t-source", &TurnState::Done);
    tree.store
        .conn
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES('p-other','Other');
         UPDATE threads SET project_id='p-book',project_state='chosen' WHERE id='t-source';",
        )
        .unwrap();
    let source = message_link(
        "t-source",
        ForkPoint {
            turn: 1,
            message: ForkMessage::Message,
        },
    )
    .unwrap();
    let draft = |text: &str| NoteDraft {
        kind: NoteKind::Fact,
        text: text.into(),
        source: Some(source.clone()),
    };
    let note = tree
        .store
        .add_note("p-book", draft("Private index note"), false, 4)
        .unwrap();
    let turn = start(&tree, &message(&first, 1, "read")).unwrap();
    tree.store
        .remember_goal_notes("book", turn, &[(note.id.clone(), 1)])
        .unwrap();
    let planned = recovery::planned_wait("Private index note");
    let error = tree
        .store
        .insert_wait_on(&planned, Some(turn), &["t-source"])
        .unwrap_err();
    assert!(error.contains("note") && !error.contains("Private index"));
    assert!(tree.store.wait(&planned.id).unwrap().is_none());
    tree.store.insert_wait_on(&planned, Some(turn), &[]).unwrap();
    assert_eq!(tree.store.wait(&planned.id).unwrap().unwrap(), planned);
    assert!(tree.store.delete_wait(&planned.id).unwrap());
    tree.store
        .conn
        .execute(
            "UPDATE turns SET answer='Private index note' WHERE thread_id='book' AND turn_number=?1",
            [turn as i64],
        )
        .unwrap();
    tree.end("book", &TurnState::Done);
    tree.reopen();
    let check = |state, unavailable: &[&str]| {
        let page = tree.store.read_project_goals(&query, false, &[], unavailable).unwrap();
        assert!(!serde_json::to_string(&page).unwrap().contains("Private index"));
        assert!(page.status[&other].evidence.is_empty());
        let answer = page.status[&first].result.as_ref().unwrap();
        assert!(answer.answered && answer.excerpt.is_none());
        let evidence = &page.status[&first].evidence;
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0].state, state);
        assert_eq!(evidence[0].turn, turn);
        assert_eq!(evidence[0].note.is_some(), state != State::Unavailable);
        assert_eq!(evidence[0].note_revision, (state != State::Unavailable).then_some(1));
    };
    check(State::Unchanged, &[]);
    check(State::Unavailable, &["t-source"]);
    for (hide, show) in [
        (
            "UPDATE threads SET archived=1 WHERE id='t-source'",
            "UPDATE threads SET archived=0 WHERE id='t-source'",
        ),
        (
            "UPDATE threads SET project_id='p-other' WHERE id='t-source'",
            "UPDATE threads SET project_id='p-book' WHERE id='t-source'",
        ),
        (
            "UPDATE threads SET project_state='pending' WHERE id='t-source'",
            "UPDATE threads SET project_state='chosen' WHERE id='t-source'",
        ),
        (
            "INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd) VALUES('t-source','book',1,'desk','/tmp')",
            "DELETE FROM thread_sides WHERE child='t-source'",
        ),
    ] {
        tree.store.conn.execute(hide, []).unwrap();
        check(State::Unavailable, &[]);
        tree.store.conn.execute(show, []).unwrap();
        check(State::Unchanged, &[]);
    }
    let link = OpenGoalSource {
        version: GOAL_VERSION,
        project: query.project.clone(),
        thread: query.thread.clone(),
        revision: 1,
        request: 1,
        goal: first.clone(),
        link: GoalLink {
            thread: "book".into(),
            turn,
            target: GoalDestination::Evidence { index: 0 },
        },
    };
    assert!(tree.store.goal_source_available(&link, &[], &[]).unwrap());
    assert!(!tree.store.goal_source_available(&link, &[], &["book"]).unwrap());
    let mut forged = link.clone();
    forged.link.thread = "t-source".into();
    assert!(!tree.store.goal_source_available(&forged, &[], &[]).unwrap());
    tree.store
        .correct_note("p-book", &note.id, Some(1), draft("Private index revision"), 31)
        .unwrap();
    check(State::Stale, &[]);
    tree.store.delete_thread("t-source", 32).unwrap();
    check(State::Unavailable, &[]);
    tree.store.forget_note("p-book", &note.id, 2).unwrap();
    check(State::Unavailable, &[]);
    assert_eq!(
        tree.store
            .conn
            .query_row("SELECT count(note) FROM goal_note_sources", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    tree.close();
}

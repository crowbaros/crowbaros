use super::super::branches::{Tree, folder};
use super::super::limits::{limited, ordinary};
use super::*;
use crowbar_protocol::lever::{DelegateAccess, GoalWork, QueuedState, RecoveryAction, TaskReport};

mod continuations;
mod handoff;
mod integration;
mod ordering;
mod routing;
mod scope;
mod status;

fn setup(name: &str) -> (Tree, ProjectGoals, [String; 2]) {
    let tree = Tree::new(name);
    let query = conversation(&tree.store, "book", MESSAGE);
    let goals = [1, 2].map(|key| {
        let request = request(&query, key, add("Read the chapter"));
        tree.store
            .change_goal(&request, true, GoalActor::Drawer, 3)
            .unwrap()
            .0
            .goal
            .goal
    });
    (tree, query, goals)
}

fn message(goal: &str, revision: u64, key: &str) -> ConversationSend {
    ConversationSend {
        project: "p-book".into(),
        goal: Some(Box::new(GoalWork {
            goal: goal.into(),
            expected_revision: revision,
        })),
        key: Some(key.into()),
        digest: [3; 32],
    }
}

fn start(tree: &Tree, send: &ConversationSend) -> Result<u64, crate::store::BeginTurnError> {
    tree.store.begin_turn_with_attachments(
        "book",
        None,
        "Read the chapter",
        None,
        TurnAttachments {
            from_person: true,
            conversation: Some(send),
            ..Default::default()
        },
        6,
    )
}

fn stop(query: &ProjectGoals, goal: &str, revision: u64) -> ChangeGoal {
    request(
        query,
        100,
        GoalChange::Stop {
            goal: goal.into(),
            expected_revision: revision,
        },
    )
}

fn resume(tree: &Tree, query: &ProjectGoals, goal: &str, revision: u64) {
    let resume = request(
        query,
        101,
        GoalChange::Resume {
            goal: goal.into(),
            expected_revision: revision,
        },
    );
    let (receipt, effects) = tree.store.change_goal(&resume, false, GoalActor::Terminal, 40).unwrap();
    assert_eq!(receipt.goal.state, GoalState::Open);
    assert!(effects.turns.is_empty() && effects.groups.is_empty());
}

fn wait(tree: &Tree, thread: &str, id: &str) -> WaitRecord {
    set_wait(tree, thread, id, true)
}

fn set_wait(tree: &Tree, thread: &str, id: &str, repeat: bool) -> WaitRecord {
    let wait = WaitRecord {
        id: id.into(),
        thread_id: thread.into(),
        kind: "notification_arrived".into(),
        spec: "{}".into(),
        what: "A notification arrives".into(),
        repeat,
        held: None,
        held_at: None,
        lifted_at: None,
        next_at: None,
        pending: Some("{}".into()),
        fired: Vec::new(),
        turns: 0,
        created_at: 12,
    };
    tree.store
        .insert_wait_on(&wait, Some(tree.last_turn(thread)), &[])
        .unwrap();
    wait
}

fn queue(tree: &Tree, send: Option<&ConversationSend>) -> QueuedRecord {
    enqueue(tree, "book", send, None).unwrap()
}

fn enqueue(
    tree: &Tree,
    thread: &str,
    send: Option<&ConversationSend>,
    return_from: Option<u64>,
) -> Result<QueuedRecord, String> {
    tree.store.insert_queued(NewQueuedTurn {
        return_from,
        conversation: send,
        thread_id: thread,
        catalog_folder: None,
        turn_number: tree.last_turn(thread),
        text: "Read the chapter",
        has_quotes: false,
        from_surface: false,
        from_person: return_from.is_none(),
        requires_caller: false,
        sent_by: None,
        had_shares: false,
        images: None,
        documents: None,
        delegate: None,
        mode: None,
        state: QueuedState::Queued,
        now: 11,
    })
}

fn take(tree: &Tree, queued: &QueuedRecord) -> Result<u64, crate::store::BeginTurnError> {
    tree.store.begin_turn_with_attachments(
        "book",
        None,
        &queued.text,
        None,
        TurnAttachments {
            queued_id: Some(&queued.id),
            from_person: true,
            ..Default::default()
        },
        25,
    )
}

#[test]
fn groups_given_on_a_report_and_nested_assignments_keep_their_origin_after_the_parent_moves_on() {
    let (tree, query, [first, second]) = setup("goal-successive");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let given = tree.give("book", &["done", "still-working", "separate"]);
    let nested = tree.give("still-working", &["nested"]).remove(0);
    let beyond = tree.give("separate", &["beyond"]).remove(0);
    let detached = wait(&tree, "beyond", "outside");
    let attached = wait(&tree, "nested", "inside");
    tree.end("book", &TurnState::Done);
    tree.end("done", &TurnState::Done);
    let (returned, results) = tree.deliver("book").unwrap();
    assert_eq!(results, [given[0].clone()]);
    assert_eq!(returned, turn + 1);
    let later = tree.give("book", &["later"]).remove(0);
    let pending = tree.request("book", 1, &TaskReport::Group);
    tree.end("book", &TurnState::Done);
    assert!(!tree.store.promote("separate", &given[2]).unwrap().is_empty());
    let other = start(&tree, &message(&second, 1, "two")).unwrap();
    let sibling = tree.give("book", &["sibling"]).remove(0);
    let unrelated = tree.give("top", &["unrelated"]).remove(0);
    let scope = tree.store.project_goals(&query, true).unwrap().goals;
    let ours = scope[0].scope.as_deref().unwrap();
    assert_eq!((ours.turn, ours.groups, ours.working, ours.waits), (None, 3, 3, 1));
    assert_eq!(scope[1].scope.as_ref().unwrap().turn, Some(other));
    let stopped = stop(&query, &first, 1);
    let (_, effects) = tree.store.change_goal(&stopped, false, GoalActor::Drawer, 26).unwrap();
    for task in [&given[1], &nested, &later] {
        assert!(effects.turns.contains(&tree.child(task)));
        assert_eq!(tree.delivery(task), "suppressed");
        assert_eq!(tree.text("SELECT stop_scope FROM tasks WHERE id=?1", task), "task");
    }
    assert!(effects.turns.iter().all(|at| at.thread != "book" || at.turn != other));
    for task in [&given[2], &beyond, &sibling, &unrelated] {
        assert!(!effects.turns.contains(&tree.child(task)));
        assert_eq!(tree.state(task), "working");
        assert_eq!(
            tree.text("SELECT coalesce(stop_scope,'free') FROM tasks WHERE id=?1", task),
            "free"
        );
    }
    assert_eq!(tree.store.wait(&detached.id).unwrap(), Some(detached));
    assert_eq!(effects.waits.len(), 1);
    assert_eq!(effects.waits[0].id, attached.id);
    assert!(tree.store.promote("still-working", &given[1]).unwrap().is_empty());
    tree.end("nested", &TurnState::Done);
    tree.end("still-working", &TurnState::Done);
    tree.end("later", &TurnState::Done);
    assert_eq!(tree.state(&given[0]), "done");
    assert_eq!(tree.arrival(&given[0]), "arrived");
    assert_eq!(tree.arrival(&later), "never");
    assert!(
        tree.store
            .begin_group(
                &pending,
                &folder(),
                &[ordinary("late", "full-access")],
                admission(false, 28)
            )
            .is_err()
    );
    assert!(tree.store.thread_meta("late").unwrap().is_none());
    tree.end("book", &TurnState::Done);
    tree.end("sibling", &TurnState::Done);
    assert_eq!(tree.deliver("book"), Some((other + 1, vec![sibling])));
    tree.close();
}

#[test]
fn stop_closes_a_ready_start_and_queued_messages_without_consuming_another_goals_turn() {
    let (mut tree, query, [first, second]) = setup("goal-queue");
    start(&tree, &message(&first, 1, "one")).unwrap();
    let tasks = tree
        .try_give_in_order("book", &["source", "after"], &[&[], &[1]], &TaskReport::Group)
        .unwrap();
    let page = tree.store.project_goals(&query, true).unwrap();
    assert_eq!(page.goals[0].scope.as_ref().unwrap().starting, 1);
    tree.end("source", &TurnState::Done);
    assert_eq!(tree.store.due_tasks().unwrap()[0].task.id, tasks[1]);
    let waiting = queue(&tree, Some(&message(&first, 1, "waiting")));
    let kept = queue(&tree, Some(&message(&second, 1, "kept")));
    let personal = queue(&tree, None);
    assert_eq!(tree.state(&tasks[1]), "starting");
    assert!(tree.store.due_tasks().unwrap().is_empty());
    let scope = tree.store.project_goals(&query, true).unwrap().goals;
    assert_eq!(scope[0].scope.as_ref().unwrap().starting, 1);
    assert_eq!(scope[0].scope.as_ref().unwrap().queued, 1);
    assert_eq!(scope[1].scope.as_ref().unwrap().queued, 1);
    let (_, effects) = tree
        .store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 22)
        .unwrap();
    assert_eq!(effects.queued.len(), 1);
    assert_eq!(effects.queued[0].0, "book");
    assert_eq!(effects.queued[0].1.len(), 1);
    assert_eq!(effects.queued[0].1[0].1.id, waiting.id);
    assert_eq!(effects.queued[0].1[0].1.state, QueuedState::Dropped);
    assert_eq!(tree.state(&tasks[0]), "done");
    assert_eq!(tree.state(&tasks[1]), "stopped");
    assert!(
        tree.store
            .begin_waiting(&tasks[1], &ordinary("after", "full-access"), 23, PROJECT_LIMIT)
            .unwrap()
            .is_none()
    );
    assert!(tree.store.thread_meta("after").unwrap().is_none());
    tree.end("book", &TurnState::Stopped);
    tree.reopen();
    assert!(tree.store.due_tasks().unwrap().is_empty());
    assert!(take(&tree, &waiting).is_err());
    assert!(
        tree.store
            .conversation_target("p-book", Some(("waiting", &[3; 32])))
            .is_err()
    );
    let turn = take(&tree, &kept).unwrap();
    assert!(matches!(tree.store.goal_turn("book", turn), Ok(GoalTurn::Open)));
    tree.end("book", &TurnState::Done);
    let next = take(&tree, &personal).unwrap();
    assert!(matches!(tree.store.goal_turn("book", next), Ok(GoalTurn::Unscoped)));
    tree.close();
}

#[test]
fn a_stop_commits_all_or_nothing_and_resume_never_revives_an_old_origin() {
    let (mut tree, query, [first, second]) = setup("goal-atomic");
    let origin = start(&tree, &message(&first, 1, "one")).unwrap();
    let wait = wait(&tree, "book", "w-goal");
    tree.end("book", &TurnState::Done);
    let awake = tree.store.begin_wait_turn(&wait, "Notification", 14).unwrap();
    let task = tree.give("book", &["assigned"]).remove(0);
    let queued = queue(&tree, Some(&message(&first, 1, "pending")));
    let edit = request(
        &query,
        3,
        GoalChange::Edit {
            goal: first.clone(),
            expected_revision: 1,
            text: "Only read the first page".into(),
            done_when: None,
            stop_when: None,
        },
    );
    tree.store.change_goal(&edit, false, GoalActor::Terminal, 15).unwrap();
    assert!(
        tree.store
            .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 16)
            .is_err()
    );
    let stale = message(&first, 1, "late");
    assert!(
        tree.store
            .check_goal_work("p-book", "book", stale.goal.as_ref().unwrap())
            .is_err()
    );
    let current = stop(&query, &first, 2);
    tree.store
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_drop BEFORE UPDATE OF state ON queued WHEN NEW.state='dropped'
         BEGIN SELECT RAISE(ABORT, 'could not drop'); END;",
        )
        .unwrap();
    assert!(tree.store.change_goal(&current, false, GoalActor::Drawer, 17).is_err());
    assert_eq!(tree.delivery(&task), "collecting");
    assert_eq!(tree.store.queued_of("book", false).unwrap()[0].1, queued);
    assert!(tree.store.wait(&wait.id).unwrap().unwrap().held.is_none());
    assert_eq!(tree.store.project_goals(&query, false).unwrap().goals[0].revision, 2);
    tree.store.conn.execute_batch("DROP TRIGGER fail_drop").unwrap();
    let (receipt, effects) = tree.store.change_goal(&current, false, GoalActor::Drawer, 18).unwrap();
    assert_eq!(receipt.goal.revision, 3);
    assert!(
        effects
            .turns
            .iter()
            .any(|turn| turn.thread == "book" && turn.turn == awake)
    );
    assert_eq!(effects.waits[0].held.as_deref(), Some("goal"));
    assert!(effects.waits[0].pending.is_none());
    assert!(tree.try_give("book", &["late"], &TaskReport::Each).is_err());
    assert!(
        tree.store
            .insert_wait_on(
                &WaitRecord {
                    id: "w-late".into(),
                    ..wait.clone()
                },
                Some(awake),
                &[],
            )
            .is_err()
    );
    tree.reopen();
    assert_eq!(tree.state(&task), "stopped");
    assert_eq!(tree.delivery(&task), "suppressed");
    assert!(start(&tree, &message(&first, 3, "early")).is_err());
    resume(&tree, &query, &first, 3);
    assert!(tree.store.lift_waits("book", 41).unwrap().is_empty());
    assert!(tree.store.begin_wait_turn(&wait, "Notification", 42).is_err());
    assert!(
        tree.store
            .begin_turn_with_attachments(
                "book",
                None,
                "Read the chapter",
                None,
                TurnAttachments {
                    retried_turn: Some(origin),
                    from_person: true,
                    ..Default::default()
                },
                43
            )
            .is_err()
    );
    assert!(tree.try_give("book", &["late"], &TaskReport::Each).is_err());
    assert!(take(&tree, &queued).is_err());
    let fresh = start(&tree, &message(&first, 4, "fresh")).unwrap();
    let (again, empty) = tree
        .store
        .change_goal(&current, false, GoalActor::Terminal, 45)
        .unwrap();
    assert!(again.replayed && empty.turns.is_empty() && empty.groups.is_empty());
    assert_eq!(again.goal, receipt.goal);
    assert!(matches!(tree.store.goal_turn("book", fresh), Ok(GoalTurn::Open)));
    let saved = tree.store.project_goals(&query, true).unwrap().goals;
    assert_eq!(saved[0].scope.as_ref().unwrap().turn, Some(fresh));
    assert_eq!(saved[1].goal, second);
    assert!(saved[1].scope.is_none());
    tree.close();
}

#[test]
fn a_reused_child_only_answers_to_the_goal_of_its_current_assignment() {
    let (mut tree, query, [first, second]) = setup("goal-reuse");
    tree.limited = true;
    start(&tree, &message(&first, 1, "one")).unwrap();
    let previous = tree.give("book", &["reader"]).remove(0);
    tree.end("reader", &TurnState::Done);
    tree.end("book", &TurnState::Done);
    tree.keep_sessions();
    let turn = start(&tree, &message(&second, 1, "two")).unwrap();
    let mut next = tree.request("book", 1, &TaskReport::Each);
    next.assignments[0].continue_child = Some("reader".into());
    let mut plan = limited("reader", DelegateAccess::Commands);
    if let DelegatePlan::Limited { session_id, .. } = &mut plan {
        *session_id = Some("reader".into());
    }
    assert!(
        tree.store
            .begin_group(&next, &folder(), std::slice::from_ref(&plan), admission(false, 25))
            .is_err()
    );
    tree.store
        .conn
        .execute(
            "UPDATE goal_turns SET goal=?1 WHERE thread='book' AND turn=?2",
            rusqlite::params![first, turn as i64],
        )
        .unwrap();
    let (_, tasks) = tree
        .store
        .begin_group(&next, &folder(), &[plan], admission(false, 25))
        .unwrap();
    let current = &tasks[0].id;
    tree.store
        .conn
        .execute(
            "UPDATE goal_turns SET goal=?1 WHERE (thread='book' AND turn=?2) OR assignment=?3",
            rusqlite::params![second, turn as i64, current],
        )
        .unwrap();
    assert_ne!(current, &previous);
    let (_, effects) = tree
        .store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 26)
        .unwrap();
    assert!(!effects.turns.contains(&tree.child(current)));
    assert_eq!(tree.state(&previous), "done");
    assert_eq!(tree.arrival(&previous), "never");
    assert_eq!(tree.state(current), "working");
    assert_eq!(tree.delivery(current), "collecting");
    assert!(matches!(tree.store.goal_turn("reader", 2), Ok(GoalTurn::Open)));
    assert_eq!(
        tree.store.project_goals(&query, true).unwrap().goals[1]
            .scope
            .as_ref()
            .unwrap()
            .working,
        1
    );
    tree.close();
}

#[test]
fn goal_stop_scope_counts_a_ready_individual_report_while_its_group_is_collecting() {
    let (tree, query, [first, _]) = setup("goal-each");
    start(&tree, &message(&first, 1, "one")).unwrap();
    let tasks = tree.give("book", &["reader", "sibling"]);
    tree.end("book", &TurnState::Done);
    tree.end("reader", &TurnState::Done);
    assert_eq!(tree.delivery(&tasks[0]), "collecting");
    assert_eq!(tree.arrival(&tasks[0]), "next");
    let page = tree.store.project_goals(&query, false).unwrap();
    let scope = page.goals[0].scope.as_deref().unwrap();
    assert_eq!((scope.groups, scope.working, scope.reports), (1, 1, 1));
    tree.store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 24)
        .unwrap();
    tree.end("sibling", &TurnState::Stopped);
    assert_eq!(tree.state(&tasks[0]), "done");
    assert_eq!(tree.arrival(&tasks[0]), "never");
    assert!(tree.deliver("book").is_none());
    tree.close();
}

#[test]
fn a_saved_recovery_cannot_deliver_a_held_result_after_stop_even_after_resume() {
    let (mut tree, query, [first, second]) = setup("goal-held");
    start(&tree, &message(&first, 1, "one")).unwrap();
    let old = tree.give("book", &["reader"]).remove(0);
    tree.end("reader", &TurnState::Done);
    tree.end("book", &TurnState::Done);
    start(&tree, &message(&second, 1, "two")).unwrap();
    let other = tree.give("book", &["sibling"]).remove(0);
    tree.end("sibling", &TurnState::Done);
    tree.end("book", &TurnState::Done);
    tree.keep_sessions();
    tree.reopen();
    let action = RecoveryAction::ReturnResults {};
    let recovery = tree.offered("book", &old, &action).unwrap();
    let plan = tree.store.recovery_plan(&recovery, &folder()).unwrap().unwrap();
    assert_eq!(
        tree.store.project_goals(&query, true).unwrap().goals[0]
            .scope
            .as_ref()
            .unwrap()
            .reports,
        1
    );
    tree.store
        .change_goal(&stop(&query, &first, 1), true, GoalActor::Terminal, 31)
        .unwrap();
    resume(&tree, &query, &first, 2);
    tree.reopen();
    assert_eq!(tree.delivery(&old), "suppressed");
    assert_eq!(tree.state(&old), "done");
    assert!(
        tree.store
            .recover_assignments(&recovery, &folder(), &plan, admission(true, 41))
            .is_err()
    );
    assert!(tree.offered("book", &old, &action).is_none());
    assert_eq!(tree.delivery(&other), "held");
    let allowed = tree.offered("book", &other, &action).unwrap();
    let approved = tree.store.recovery_plan(&allowed, &folder()).unwrap().unwrap();
    tree.store
        .recover_assignments(&allowed, &folder(), &approved, admission(true, 42))
        .unwrap();
    let (turn, results) = tree.deliver("book").unwrap();
    assert_eq!(results, [other]);
    assert_eq!(
        tree.store.project_goals(&query, false).unwrap().goals[1]
            .scope
            .as_ref()
            .unwrap()
            .turn,
        Some(turn)
    );
    tree.close();
}

#[test]
fn accepted_delayed_starts_and_recovered_assignments_keep_their_owners() {
    let (mut tree, query, [first, _]) = setup("goal-after");
    tree.limited = true;
    start(&tree, &message(&first, 1, "one")).unwrap();
    let tasks = tree
        .try_give_in_order("book", &["source", "after"], &[&[], &[1]], &TaskReport::Group)
        .unwrap();
    tree.end("source", &TurnState::Done);
    assert_eq!(tree.start(), [tasks[1].clone()]);
    assert!(matches!(tree.store.goal_turn("after", 1), Ok(GoalTurn::Open)));
    tree.keep_sessions();
    tree.end("book", &TurnState::Done);
    tree.reopen();
    let resume = RecoveryAction::for_task(&tree.summary(&tasks[1])).unwrap();
    let request = tree.offered("book", &tasks[1], &resume).unwrap();
    let plan = tree.store.recovery_plan(&request, &folder()).unwrap().unwrap();
    tree.store
        .recover_assignments(&request, &folder(), &plan, admission(true, 31))
        .unwrap();
    let child = tree.child(&tasks[1]);
    assert_eq!(child.turn, 2);
    let (_, effects) = tree
        .store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 32)
        .unwrap();
    assert!(effects.turns.contains(&child));
    assert_eq!(tree.delivery(&tasks[1]), "suppressed");
    assert_eq!(tree.state(&tasks[0]), "done");
    tree.close();
}

#[test]
fn a_new_message_does_not_release_a_stopped_goal_wait_or_reuse_its_approval() {
    let (tree, query, [first, second]) = setup("goal-authority");
    start(&tree, &message(&first, 1, "one")).unwrap();
    let saved = wait(&tree, "book", "saved");
    let queued = queue(&tree, Some(&message(&second, 1, "next")));
    let ordinary = queue(&tree, None);
    tree.store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 22)
        .unwrap();
    tree.end("book", &TurnState::Stopped);
    tree.store.set_thread_mode("book", "full-access", 24).unwrap();
    let after = tree.store.queued_of("book", false).unwrap();
    assert_eq!(after[0].1.id, queued.id);
    assert!(tree.store.queued_goal_access_changed("book", &after[0].1.id).unwrap());
    assert!(take(&tree, &queued).is_err());
    assert_eq!(after[1].1, ordinary);
    assert!(tree.store.lift_waits("book", 25).unwrap().is_empty());
    tree.store.set_wait_pending(&saved.id, Some("{}")).unwrap();
    let held = tree.store.wait(&saved.id).unwrap().unwrap();
    assert_eq!(held.held.as_deref(), Some("goal"));
    assert!(held.pending.is_none());
    tree.close();
}

#[test]
fn a_thread_stop_can_drop_goal_and_ordinary_messages_without_reading_the_thread() {
    let (tree, _, [first, second]) = setup("goal-stop-unreadable");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let scoped = queue(&tree, Some(&message(&second, 1, "queued")));
    let ordinary = queue(&tree, None);
    tree.store
        .conn
        .execute_batch("ALTER TABLE threads RENAME TO threads_away")
        .unwrap();
    assert!(tree.store.queued_goal_access_changed("book", &scoped.id).is_err());
    let dropped = tree.store.drop_queued("book", None).unwrap();
    assert_eq!(dropped.len(), 2);
    for ((behind, item), expected) in dropped.iter().zip([scoped, ordinary]) {
        assert_eq!(*behind, turn);
        assert_eq!(item.id, expected.id);
        assert_eq!(item.state, QueuedState::Dropped);
    }
    assert!(tree.store.drop_queued("book", None).unwrap().is_empty());
    tree.store
        .conn
        .execute_batch("ALTER TABLE threads_away RENAME TO threads")
        .unwrap();
    assert!(tree.store.queued_of("book", false).unwrap().is_empty());
    tree.close();
}

#[test]
fn group_pause_goal_stop_releases_an_interrupted_child_with_a_suppressed_report() {
    let (tree, query, [first, second]) = setup("goal-paused-report");
    start(&tree, &message(&first, 1, "one")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    let group = tree.group_of(&task);
    tree.store.set_group_pause("book", &group, true).unwrap().unwrap();
    tree.end("reader", &TurnState::Interrupted);
    tree.end("book", &TurnState::Done);
    let turn = start(&tree, &message(&second, 1, "two")).unwrap();
    tree.store.stop_tasks(Some("book"), Some(turn), None).unwrap();
    assert_eq!(tree.state(&task), "interrupted");
    assert_eq!(tree.delivery(&task), "suppressed");
    assert!(tree.store.assignment_paused("reader").unwrap());
    let (_, stopped) = tree
        .store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Terminal, 23)
        .unwrap();
    assert_eq!(stopped.groups, [("book".to_owned(), group.clone())]);
    assert!(!tree.store.assignment_paused("reader").unwrap());
    assert!(!tree.store.group_paused(&group).unwrap());
    assert!(tree.store.group_tasks("book", &group).unwrap()[0].group_stopped);
    tree.close();
}

#[test]
fn group_pause_goal_stop_announces_the_queued_answer_once_and_keeps_personal_messages() {
    let (tree, query, [goal, _]) = setup("goal-paused-answers");
    let parent_turn = start(&tree, &message(&goal, 1, "one")).unwrap();
    let tasks = tree.give("book", &["reader", "writer"]);
    let group = tree.group_of(&tasks[0]);
    let turn = tree.last_turn("reader");
    let ask = RootAskRecord {
        id: "first".into(),
        thread_id: "reader".into(),
        turn,
        request: "{}".into(),
        title: "Check".into(),
    };
    tree.store.insert_root_ask(&ask, 11).unwrap();
    let reminder = wait(&tree, "reader", "chapter");
    tree.store.set_group_pause("book", &group, true).unwrap().unwrap();
    tree.store.forget_root_ask(&ask.id).unwrap();
    tree.store
        .insert_root_ask(
            &RootAskRecord {
                id: "second".into(),
                thread_id: "writer".into(),
                turn: tree.last_turn("writer"),
                ..ask
            },
            12,
        )
        .unwrap();
    let answer = enqueue(&tree, "reader", None, Some(turn)).unwrap();
    let follow_up = enqueue(&tree, "reader", None, None).unwrap();
    let personal = queue(&tree, None);
    let (_, stopped) = tree
        .store
        .change_goal(&stop(&query, &goal, 1), false, GoalActor::Drawer, 23)
        .unwrap();
    assert_eq!(stopped.queued.len(), 1);
    assert_eq!(stopped.queued[0].0, "reader");
    assert_eq!(stopped.queued[0].1.len(), 2);
    for ((at, item), expected) in stopped.queued[0].1.iter().zip([answer, follow_up]) {
        assert_eq!(*at, turn);
        assert_eq!(item.id, expected.id);
        assert_eq!(item.state, QueuedState::Dropped);
    }
    assert_eq!(tree.store.queued_of("book", false).unwrap(), [(parent_turn, personal)]);
    assert_eq!(stopped.waits.len(), 1);
    assert_eq!(stopped.waits[0].id, reminder.id);
    assert!(tree.store.root_asks().unwrap().is_empty());
    let remaining = tree.store.take_stopped_group_inputs().unwrap();
    assert!(remaining.queued.is_empty() && remaining.asks.is_empty() && remaining.waits.is_empty());
    tree.close();
}

#[test]
fn pending_asks_and_parked_answers_follow_the_asking_turn_even_after_another_goal_takes_over() {
    let (mut tree, query, [first, second]) = setup("goal-asks");
    let source = start(&tree, &message(&first, 1, "one")).unwrap();
    let child = tree.give("book", &["reader"]).remove(0);
    let ask = RootAskRecord {
        id: "first".into(),
        thread_id: "book".into(),
        turn: source,
        request: "{}".into(),
        title: "Check".into(),
    };
    tree.store.insert_root_ask(&ask, 11).unwrap();
    tree.end("book", &TurnState::Done);
    let turn = start(&tree, &message(&second, 1, "two")).unwrap();
    let keep = RootAskRecord {
        id: "second".into(),
        turn,
        ..ask.clone()
    };
    tree.store.insert_root_ask(&keep, 12).unwrap();
    let other = wait(&tree, "book", "another");
    let answer = enqueue(&tree, "book", None, Some(source)).unwrap();
    let attached = enqueue(&tree, "reader", None, Some(tree.child(&child).turn)).unwrap();
    let later = enqueue(&tree, "book", None, Some(turn)).unwrap();
    let rows = tree.store.project_goals(&query, false).unwrap().goals;
    for (row, count) in rows.iter().zip([2, 1]) {
        let scope = row.scope.as_ref().unwrap();
        assert_eq!((scope.queued, scope.background), (count, 1));
    }
    let (_, stopped) = tree
        .store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Terminal, 18)
        .unwrap();
    assert_eq!(stopped.queued.len(), 2);
    for (thread, items) in stopped.queued {
        assert_eq!(items.len(), 1);
        let expected = if thread == "book" { &answer } else { &attached };
        assert_eq!(items[0].1.id, expected.id);
    }
    assert!(tree.store.insert_root_ask(&ask, 19).is_err());
    assert!(enqueue(&tree, "book", None, Some(source)).is_err());
    tree.end("book", &TurnState::Done);
    tree.reopen();
    assert_eq!(tree.store.root_asks().unwrap(), [keep]);
    assert_eq!(tree.store.wait(&other.id).unwrap(), Some(other.clone()));
    assert_eq!(tree.store.queued_of("book", false).unwrap(), [(turn, later.clone())]);
    let returned = take(&tree, &later).unwrap();
    tree.end("book", &TurnState::Done);
    let awake = tree.store.begin_wait_turn(&other, "Notification", 33).unwrap();
    let stop = request(
        &query,
        102,
        GoalChange::Stop {
            goal: second,
            expected_revision: 1,
        },
    );
    let (_, effects) = tree.store.change_goal(&stop, false, GoalActor::Terminal, 34).unwrap();
    for number in [returned, awake] {
        assert!(
            effects
                .turns
                .iter()
                .any(|child| child.thread == "book" && child.turn == number)
        );
    }
    assert!(tree.store.root_asks().unwrap().is_empty());
    tree.close();
}

#[test]
fn a_turn_stop_is_part_of_the_goal_commit_before_the_harness_is_told() {
    let (mut tree, query, [goal, _]) = setup("goal-stop-crash");
    let turn = start(&tree, &message(&goal, 1, "check")).unwrap();
    let tasks = tree.give("book", &["reader"]);
    let request = stop(&query, &goal, 1);
    tree.store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
             BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    let failed = tree.store.change_goal(&request, false, GoalActor::Drawer, 18);
    assert!(matches!(failed, Err(crate::project::ProjectError::Storage(_))));
    assert_eq!(tree.state(&tasks[0]), "working");
    tree.store.conn.execute_batch("DROP TRIGGER full").unwrap();
    let (saved, _) = tree.store.change_goal(&request, false, GoalActor::Drawer, 19).unwrap();
    assert!(!saved.replayed);
    assert_eq!(saved.goal.state, GoalState::Stopped);
    for _ in 0..2 {
        tree.reopen();
        assert_eq!(tree.store.turn_state("book", turn).unwrap(), Some(TurnState::Stopped));
        assert_eq!(tree.store.turn_state("reader", 1).unwrap(), Some(TurnState::Stopped));
        assert_eq!(tree.state(&tasks[0]), "stopped");
        assert_eq!(tree.arrival(&tasks[0]), "never");
    }
    tree.close();
}

#[test]
fn a_subagents_stop_commits_with_its_goal_even_after_the_turn_finishes() {
    use crate::store::{SubagentOrigin, SubagentPatch};
    use crowbar_protocol::lever::SubagentState;

    let (mut tree, query, [goal, other]) = setup("goal-helper-stop");
    let turn = start(&tree, &message(&goal, 1, "read")).unwrap();
    let launch = |turn_number, session: &str, origin| {
        tree.store
            .upsert_subagent(
                &SubagentPatch {
                    thread_id: "book",
                    turn_number,
                    harness_session_id: session,
                    title: None,
                    origin,
                    state: Some(SubagentState::Working),
                    error: None,
                },
                9,
            )
            .unwrap();
    };
    launch(turn, "reader", SubagentOrigin::Launch);
    launch(turn, "unclaimed", SubagentOrigin::Pending(4));
    tree.end("book", &TurnState::Done);
    let next = start(&tree, &message(&other, 1, "elsewhere")).unwrap();
    launch(next, "other", SubagentOrigin::Launch);
    let request = stop(&query, &goal, 1);
    tree.store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_subagent:*'
             BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    let failed = tree.store.change_goal(&request, false, GoalActor::Drawer, 18);
    assert!(matches!(failed, Err(crate::project::ProjectError::Storage(_))));
    tree.store.conn.execute_batch("DROP TRIGGER full").unwrap();
    let (saved, _) = tree.store.change_goal(&request, false, GoalActor::Drawer, 19).unwrap();
    assert!(!saved.replayed);
    for _ in 0..2 {
        tree.reopen();
        assert_eq!(tree.store.turn_state("book", turn).unwrap(), Some(TurnState::Done));
        assert_eq!(
            tree.store.turn_state("book", next).unwrap(),
            Some(TurnState::Interrupted)
        );
        for (session, expected) in [
            ("reader", SubagentState::Stopped),
            ("unclaimed", SubagentState::Interrupted),
            ("other", SubagentState::Interrupted),
        ] {
            let state = tree.store.subagent_summary("book", session).unwrap().unwrap().state;
            assert_eq!(state, expected, "{session}");
        }
    }
    tree.close();
}

use super::*;
use crate::store::{DelegateGroup, DelegatePlan};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use std::cell::Cell;

fn unscoped(tree: &Tree) -> u64 {
    start(
        tree,
        &ConversationSend {
            goal: None,
            project: "p-book".into(),
            key: Some("both".into()),
            digest: [7; 32],
        },
    )
    .unwrap()
}

fn work(goal: &str, revision: u64) -> GoalWork {
    GoalWork {
        goal: goal.into(),
        expected_revision: revision,
    }
}

fn for_goal(tree: &Tree, goal: &str, revision: u64) -> DelegateGroup {
    let mut group = tree.request("book", 1, &TaskReport::Each);
    group.goal = Some(work(goal, revision));
    group
}

fn assign(tree: &Tree, group: &DelegateGroup, child: &str) -> Result<String, String> {
    let (_, tasks) = tree.store.begin_group(
        group,
        &folder(),
        &[ordinary(child, "full-access")],
        admission(false, 12),
    )?;
    Ok(tasks[0].id.clone())
}

fn correct(query: &ProjectGoals, goal: &str, revision: u64) -> ChangeGoal {
    request(
        query,
        100 + revision as usize,
        GoalChange::Correct {
            goal: goal.into(),
            expected_revision: revision,
            text: "Keep the second ending and restore the last sentence".into(),
            done_when: None,
            stop_when: None,
        },
    )
}

#[test]
fn goals_without_work_need_no_assignment_or_delivery_reads() {
    thread_local! {
        static READS: Cell<usize> = const { Cell::new(0) };
    }
    let (tree, query, [first, second]) = setup("goals-without-work");
    let finish = request(
        &query,
        3,
        GoalChange::Finish {
            goal: first.clone(),
            expected_revision: 1,
        },
    );
    tree.store.change_goal(&finish, true, GoalActor::Drawer, 5).unwrap();
    READS.set(0);
    tree.store.conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event| {
            if let TraceEvent::Profile(stmt, _) = event
                && stmt.sql().contains("goal_group_origins")
            {
                READS.set(READS.get() + 1);
            }
        }),
    );
    let page = tree.store.project_goals(&query, true).unwrap();
    tree.store.conn.trace_v2(TraceEventCodes::empty(), None);
    assert_eq!(page.goals.len(), 2);
    assert_eq!(page.goals[0].goal, first);
    assert_eq!(page.goals[0].state, GoalState::Finished);
    assert_eq!(page.goals[1].goal, second);
    assert!(
        page.goals
            .iter()
            .all(|g| g.routes.is_empty() && g.scope.is_none() && g.pending_stops.is_empty())
    );
    assert_eq!(READS.get(), 0);
    tree.close();
}

#[test]
fn one_request_can_give_two_goals_distinct_work_and_retry_each_receipt() {
    let tree = Tree::new("goal-routes");
    let query = conversation(&tree.store, "book", MESSAGE);
    let turn = unscoped(&tree);
    let mut choices = Vec::new();
    for (key, (text, child)) in [("Check references", "t-refs"), ("Draft endings", "t-end")]
        .into_iter()
        .enumerate()
    {
        let mut add = request(
            &query,
            key,
            GoalChange::Add {
                turn,
                text: text.into(),
                done_when: None,
                stop_when: None,
            },
        );
        let (receipt, _) = tree.store.route_goal(&add, turn, 10).unwrap();
        assert_eq!(receipt.goal.actor, GoalActor::Agent);
        assert_eq!(receipt.goal.changed_turn, Some(turn));
        assert_eq!(receipt.goal.turn, turn);
        assert!(!receipt.replayed);
        let again = tree.store.route_goal(&add, turn, 11).unwrap().0;
        assert!(again.replayed);
        assert_eq!(again.goal, receipt.goal);
        if let GoalChange::Add { text, .. } = &mut add.change {
            text.push_str(" in another copy");
        }
        assert!(tree.store.route_goal(&add, turn, 11).is_err());
        let goal = receipt.goal.goal;
        let group = for_goal(&tree, &goal, 1);
        let task = assign(&tree, &group, child).unwrap();
        tree.store.prompt_sent(child, 1).unwrap();
        let (saved, same) = tree.store.prior_group(&group).unwrap().unwrap();
        assert!(same);
        assert_eq!(saved.group, tree.group_of(&task));
        choices.push((goal, group, task));
    }
    let [(first, mut request, refs), (second, endings, draft)] = choices.try_into().unwrap_or_else(|_| unreachable!());
    assert_ne!(first, second);
    request.goal = Some(work(&second, 1));
    assert!(!tree.store.prior_group(&request).unwrap().unwrap().1);
    let page = tree.store.project_goals(&query, false).unwrap();
    assert_eq!(page.goals.len(), 2);
    for (goal, task) in page.goals.iter().zip([&refs, &draft]) {
        assert_eq!(goal.scope.as_ref().unwrap().working, 1);
        let [route] = &goal.routes[..] else {
            panic!("one assignment per goal")
        };
        assert_eq!(route.task.as_ref(), Some(task));
        assert_eq!(route.destination, Some(tree.child(task)));
        assert_eq!(route.source_turn, turn);
        assert_eq!(route.instance, "work");
        assert!(route.sent && !route.review);
        assert_eq!(
            route.link().unwrap(),
            format!("crowbar-thread://{}#turn-1", tree.child(task).thread)
        );
    }
    assert_eq!(tree.store.running_for_notice("book", turn).unwrap().working, 0);
    tree.end("book", &TurnState::Done);
    assert!(tree.store.routing_source("book", turn).is_err());
    assert!(tree.store.routing_source("t-refs", 1).is_err());
    let follow = start(&tree, &message(&second, 1, "revise")).unwrap();
    assert_eq!(tree.store.running_for_notice("book", follow).unwrap().working, 1);
    assert!(tree.store.route_goal(&correct(&query, &first, 1), follow, 21).is_err());
    assert!(assign(&tree, &for_goal(&tree, &first, 1), "t-wrong").is_err());
    let revision = correct(&query, &second, 1);
    let (saved, effects) = tree.store.route_goal(&revision, follow, 21).unwrap();
    assert_eq!(saved.goal.changed_turn, Some(follow));
    assert_eq!(saved.goal.revision, 2);
    assert_eq!(saved.goal.change, GoalChangeKind::Correct);
    assert_eq!(effects.turns, [tree.child(&draft)]);
    assert_eq!(tree.delivery(&draft), "suppressed");
    assert_eq!(tree.state(&refs), "working");
    assert_eq!(
        tree.store.routing_source("book", follow).unwrap().1,
        Some(work(&second, 2))
    );
    assert_eq!(saved.goal.routes.len(), 1);
    assert!(saved.goal.routes[0].review);
    assert!(tree.store.prior_group(&endings).unwrap().unwrap().1);
    let (again, stop) = tree.store.route_goal(&revision, follow, 22).unwrap();
    assert!(again.replayed && stop.turns.is_empty() && stop.groups.is_empty());
    assert_eq!(again.goal, saved.goal);
    assert!(assign(&tree, &for_goal(&tree, &second, 1), "t-stale").is_err());
    assert!(tree.store.thread_meta("t-stale").unwrap().is_none());
    tree.end("t-end", &TurnState::Stopped);
    let (settled, stop) = tree.store.route_goal(&revision, follow, 23).unwrap();
    assert!(settled.replayed && stop.turns.is_empty() && stop.groups.is_empty());
    let mut expected = saved.goal;
    expected.routes[0].state = crowbar_protocol::lever::TaskState::Stopped;
    assert_eq!(settled.goal, expected);
    let revised = assign(&tree, &for_goal(&tree, &second, 2), "t-new").unwrap();
    assert!(tree.store.route_goal(&correct(&query, &second, 2), follow, 23).is_err());
    assert_eq!(tree.store.project_goals(&query, false).unwrap().goals[1].revision, 2);
    assert_eq!(tree.state(&revised), "working");
    tree.close();
}

#[test]
fn results_and_successive_assignments_use_the_group_even_when_two_goals_share_one_message() {
    let (tree, query, [first, second]) = setup("goal-routed-report");
    let turn = unscoped(&tree);
    let a = assign(&tree, &for_goal(&tree, &first, 1), "t-a").unwrap();
    let b = assign(&tree, &for_goal(&tree, &second, 1), "t-b").unwrap();
    tree.end("t-a", &TurnState::Done);
    tree.end("t-b", &TurnState::Done);
    assert!(tree.store.untold_tasks("book", turn).unwrap().is_empty());
    assert!(tree.store.result_read("book", &b, turn, true, 23).unwrap().is_none());
    tree.end("book", &TurnState::Done);
    let (report, tasks) = tree.deliver("book").unwrap();
    assert_eq!(tasks, [a]);
    assert!(tree.store.untold_tasks("book", report).unwrap().is_empty());
    assert!(tree.store.result_read("book", &b, report, true, 24).unwrap().is_none());
    assert!(tree.store.routing_source("book", report).is_err());
    let next = tree.give("book", &["t-later"]).remove(0);
    tree.end("book", &TurnState::Done);
    let (other, tasks) = tree.deliver("book").unwrap();
    assert_eq!(tasks, [b]);
    let sibling = tree.give("book", &["t-sibling"]).remove(0);
    let (_, stop) = tree
        .store
        .change_goal(&correct(&query, &first, 1), false, GoalActor::Drawer, 25)
        .unwrap();
    assert!(stop.turns.contains(&tree.child(&next)));
    assert!(stop.turns.iter().all(|at| at.thread != "book" || at.turn != other));
    assert_eq!(tree.delivery(&next), "suppressed");
    assert_eq!(tree.state(&sibling), "working");
    assert!(matches!(tree.store.goal_turn("book", other), Ok(GoalTurn::Open)));
    tree.close();
}

#[test]
fn every_partition_of_three_assignments_respects_the_corrected_or_stopped_goal() {
    for mask in 0usize..8 {
        for correction in [true, false] {
            let (tree, query, goals) = setup("goal-partitions");
            let turn = unscoped(&tree);
            let assignments = [0, 1, 2].map(|index| {
                let which = (mask >> index) & 1;
                let group = for_goal(&tree, &goals[which], 1);
                (which, assign(&tree, &group, &format!("t-{index}")).unwrap())
            });
            let change = if correction {
                correct(&query, &goals[0], 1)
            } else {
                stop(&query, &goals[0], 1)
            };
            let (_, stop) = tree.store.change_goal(&change, false, GoalActor::Terminal, 25).unwrap();
            for (owner, task) in assignments {
                let child = tree.child(&task);
                assert_eq!(stop.turns.contains(&child), owner == 0);
                assert_eq!(tree.delivery(&task) == "suppressed", owner == 0);
                let scope = tree.store.goal_turn(&child.thread, child.turn).unwrap();
                assert!(scope == if owner == 0 { GoalTurn::Closed } else { GoalTurn::Open });
            }
            assert!(matches!(tree.store.goal_turn("book", turn), Ok(GoalTurn::Unscoped)));
            assert!(tree.works("book"));
            tree.close();
        }
    }
}

#[test]
fn correction_discards_a_ready_start_and_an_old_queued_message_without_repeating_either() {
    let (mut tree, query, [first, second]) = setup("goal-routed-wait");
    let turn = unscoped(&tree);
    let mut group = tree.request("book", 2, &TaskReport::Group);
    group.goal = Some(work(&first, 1));
    group.assignments[1].after = vec![1];
    let run = ordinary("t-first", "full-access");
    let wait = DelegatePlan::Waits {
        access: run.access(),
        mode: run.mode(),
        carries_tools: run.carries_tools(),
        allowed: true,
        why: None,
        copy: None,
    };
    let (_, tasks) = tree
        .store
        .begin_group(&group, &folder(), &[run, wait], admission(false, 12))
        .unwrap();
    let old = queue(&tree, Some(&message(&first, 1, "obsolete")));
    let kept = queue(&tree, Some(&message(&second, 1, "current")));
    tree.store.prompt_sent("t-first", 1).unwrap();
    tree.end("t-first", &TurnState::Done);
    assert_eq!(tree.store.due_tasks().unwrap()[0].task.id, tasks[1].id);
    let change = correct(&query, &first, 1);
    let (receipt, stop) = tree.store.route_goal(&change, turn, 21).unwrap();
    assert_eq!(receipt.goal.routes.len(), 2);
    assert!(receipt.goal.routes[0].review && receipt.goal.routes[0].sent);
    assert!(!receipt.goal.routes[1].sent && receipt.goal.routes[1].destination.is_none());
    assert_eq!(stop.queued[0].1[0].1.id, old.id);
    assert!(tree.store.due_tasks().unwrap().is_empty());
    assert!(
        tree.store
            .begin_waiting(&tasks[1].id, &ordinary("t-late", "full-access"), 22, PROJECT_LIMIT)
            .unwrap()
            .is_none()
    );
    assert!(tree.store.thread_meta("t-late").unwrap().is_none());
    assert!(tree.store.prior_group(&group).unwrap().unwrap().1);
    tree.end("book", &TurnState::Done);
    tree.reopen();
    assert!(take(&tree, &old).is_err());
    assert!(tree.store.due_tasks().unwrap().is_empty());
    let next = take(&tree, &kept).unwrap();
    assert_eq!(
        tree.store.routing_source("book", next).unwrap().1,
        Some(work(&second, 1))
    );
    tree.close();
}

#[test]
fn only_a_live_conversation_can_choose_an_attached_child_of_the_same_goal() {
    let (tree, query, [first, second]) = setup("goal-routed-child");
    let turn = unscoped(&tree);
    let task = assign(&tree, &for_goal(&tree, &first, 1), "t-reader").unwrap();
    tree.end("t-reader", &TurnState::Done);
    let mut next = for_goal(&tree, &first, 1);
    next.assignments[0].continue_child = Some("t-reader".into());
    tree.store.check_goal_route(&next, &work(&first, 1)).unwrap();
    assert!(tree.store.check_goal_route(&next, &work(&second, 1)).is_err());
    assert!(!tree.store.promote("t-reader", &task).unwrap().is_empty());
    assert!(tree.store.check_goal_route(&next, &work(&first, 1)).is_err());
    assert!(tree.store.project_goals(&query, false).unwrap().goals[0].routes[0].independent);
    let mut outside = correct(&query, &first, 1);
    outside.project = "p-elsewhere".into();
    assert!(tree.store.route_goal(&outside, turn, 23).is_err());
    assert!(tree.store.route_goal(&stop(&query, &first, 1), turn, 23).is_err());
    tree.store
        .conn
        .execute("UPDATE projects SET visibility='missing' WHERE id='p-book'", [])
        .unwrap();
    assert!(tree.store.routing_source("book", turn).is_err());
    assert!(assign(&tree, &for_goal(&tree, &first, 1), "t-outside").is_err());
    assert!(tree.store.thread_meta("t-outside").unwrap().is_none());
    tree.close();
}

#[test]
fn a_failed_repeat_keeps_the_last_actual_delivery_and_never_labels_uncertain_work_unsent() {
    let (tree, query, [first, _]) = setup("goal-repeated-delivery");
    unscoped(&tree);
    for child in ["t-confirmed", "t-uncertain"] {
        assign(&tree, &for_goal(&tree, &first, 1), child).unwrap();
    }
    tree.store.prompt_sent("t-confirmed", 1).unwrap();
    tree.store
        .conn
        .execute_batch(
            "UPDATE turns SET state='interrupted',ended_at=16 WHERE origin='assignment';
         INSERT INTO turns(thread_id,turn_number,message,state,mode,origin,created_at,ended_at,assignment_start)
         SELECT child_thread,2,'Retry','failed',access,'assignment',17,18,'send-again' FROM tasks;
         UPDATE tasks SET child_turn=2,progress_turn=1,state='failed',ended_at=18;",
        )
        .unwrap();
    let (saved, _) = tree
        .store
        .change_goal(&correct(&query, &first, 1), false, GoalActor::Terminal, 20)
        .unwrap();
    let [maybe, sent] = &saved.goal.routes[..] else {
        panic!("both attempts stay visible")
    };
    assert!(maybe.uncertain && !maybe.sent && maybe.review);
    assert!(maybe.label().contains("May have been sent"));
    assert!(sent.sent && !sent.uncertain && sent.review);
    assert_eq!(sent.link().as_deref(), Some("crowbar-thread://t-confirmed#turn-1"));
    tree.store.delete_thread("t-confirmed", 21).unwrap();
    tree.store.delete_thread("t-uncertain", 22).unwrap();
    let page = tree.store.project_goals(&query, false).unwrap();
    let routes = &page.goals[0].routes;
    assert!(routes[0].uncertain && routes[1].sent);
    assert!(routes.iter().all(|route| route.review && route.link().is_none()));
    tree.close();
}

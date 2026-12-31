mod capacity;

use super::*;
use crate::project::ProjectError;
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
    for other_busy in [false, true] {
        if other_busy {
            tree.store
                .conn
                .execute_batch(
                    "INSERT INTO projects (id,name) VALUES ('p-other','Other');
                     UPDATE threads SET project_id='p-other',project_state='chosen' WHERE id='top';",
                )
                .unwrap();
            tree.give("top", &["other"]);
        }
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
        let capacity = page.capacity.unwrap();
        assert_eq!((capacity.running, capacity.waiting), (0, 0));
        assert!(capacity.tasks.is_empty() && capacity.limit.is_some());
    }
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
    tree.keep_sessions();
    let mut reuse = tree.request("book", 1, &TaskReport::Each);
    reuse.assignments[0].continue_child = Some("t-b".into());
    let mut plan = ordinary("t-b", "full-access");
    if let DelegatePlan::Parent { session_id, .. } = &mut plan {
        *session_id = Some("t-b".into());
    }
    assert!(
        tree.store
            .begin_group(&reuse, &folder(), &[plan], admission(false, 24))
            .is_err()
    );
    assert_eq!(tree.last_turn("t-b"), 1);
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
    tree.store.prompt_sent("t-first", 1).unwrap();
    tree.end("t-first", &TurnState::Done);
    assert_eq!(tree.store.due_tasks().unwrap()[0].task.id, tasks[1].id);
    let old = queue(&tree, Some(&message(&first, 1, "obsolete")));
    let kept = queue(&tree, Some(&message(&second, 1, "current")));
    assert!(tree.store.due_tasks().unwrap().is_empty());
    let change = correct(&query, &first, 1);
    assert!(matches!(
        tree.store.route_goal(&change, turn, 21),
        Err(ProjectError::Refused(_))
    ));
    assert_eq!(tree.state(&tasks[1].id), "starting");
    assert!(tree.store.due_tasks().unwrap().is_empty());
    assert_eq!(tree.store.project_goals(&query, false).unwrap().goals[0].revision, 1);
    assert_eq!(tree.store.queued_of("book", false).unwrap().len(), 2);
    let (receipt, stop) = tree.store.change_goal(&change, false, GoalActor::Drawer, 21).unwrap();
    assert_eq!(receipt.goal.routes.len(), 2);
    assert!(receipt.goal.routes[0].review && receipt.goal.routes[0].sent);
    assert!(!receipt.goal.routes[1].sent && receipt.goal.routes[1].destination.is_none());
    assert_eq!(stop.queued[0].1[0].1.id, old.id);
    assert_eq!(tree.state(&tasks[1].id), "stopped");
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
fn the_goal_check_leaves_an_ordinary_missing_child_to_the_assignment_checks() {
    let (tree, _, [first, _]) = setup("goal-routed-missing");
    unscoped(&tree);
    let mut request = tree.request("book", 1, &TaskReport::Each);
    request.assignments[0].continue_child = Some("t-missing".into());
    tree.store.check_goal_route(&request).unwrap();
    request.goal = Some(work(&first, 1));
    assert!(tree.store.check_goal_route(&request).is_err());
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
    tree.store.check_goal_route(&next).unwrap();
    next.goal = Some(work(&second, 1));
    assert!(tree.store.check_goal_route(&next).is_err());
    next.goal = None;
    assert!(tree.store.check_goal_route(&next).is_err());
    next.goal = Some(work(&first, 1));
    assert!(!tree.store.promote("t-reader", &task).unwrap().is_empty());
    assert!(tree.store.check_goal_route(&next).is_err());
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
fn a_correction_from_the_first_queued_message_keeps_the_second_one_waiting() {
    for targeted in [true, false] {
        let (tree, query, [goal, _]) = setup("goal-routed-fifo");
        let busy = unscoped(&tree);
        let mut earlier = message(&goal, 1, "earlier");
        if !targeted {
            earlier.goal = None;
        }
        let correction = queue(&tree, Some(&earlier));
        let later = queue(&tree, Some(&message(&goal, 1, "later")));
        tree.end("book", &TurnState::Done);
        let turn = take(&tree, &correction).unwrap();
        tree.store.forget_queued(&correction.id).unwrap();
        assert!(turn > busy);
        let change = correct(&query, &goal, 1);
        assert!(matches!(
            tree.store.route_goal(&change, turn, 26),
            Err(ProjectError::Refused(_))
        ));
        assert_eq!(tree.store.queued_of("book", false).unwrap(), [(busy, later.clone())]);
        assert_eq!(tree.store.project_goals(&query, false).unwrap().goals[0].revision, 1);
        tree.end("book", &TurnState::Done);
        let next = take(&tree, &later).unwrap();
        tree.store.forget_queued(&later.id).unwrap();
        assert!(tree.store.route_goal(&change, next, 28).is_ok());
        tree.close();
    }
}

#[test]
fn the_agent_keeps_a_persons_message_waiting_on_an_attached_child_until_the_person_chooses() {
    let (tree, query, [goal, other]) = setup("goal-child-message");
    let turn = unscoped(&tree);
    let task = assign(&tree, &for_goal(&tree, &goal, 1), "t-reader").unwrap();
    let message = enqueue(&tree, "t-reader", None, None).unwrap();
    let change = correct(&query, &goal, 1);
    assert!(matches!(
        tree.store.route_goal(&change, turn, 26),
        Err(ProjectError::Refused(_))
    ));
    assert_eq!(tree.state(&task), "working");
    assert_eq!(tree.store.project_goals(&query, false).unwrap().goals[0].revision, 1);
    let mut sibling = correct(&query, &other, 1);
    sibling.key = format!("{:032x}", 400);
    tree.store.route_goal(&sibling, turn, 27).unwrap();
    assert_eq!(tree.store.queued_of("t-reader", false).unwrap(), [(1, message)]);
    tree.store.change_goal(&change, false, GoalActor::Drawer, 28).unwrap();
    assert!(tree.store.queued_of("t-reader", false).unwrap().is_empty());
    tree.close();
}

#[test]
fn goal_status_promotion_before_the_prompt_preserves_the_receipt_even_after_the_child_is_deleted() {
    let (tree, query, [goal, _]) = setup("goal-early-promotion");
    unscoped(&tree);
    let group = for_goal(&tree, &goal, 1);
    let (_, tasks) = tree
        .store
        .begin_group(
            &group,
            &folder(),
            &[limited("t-early", DelegateAccess::Commands)],
            admission(false, 12),
        )
        .unwrap();
    assert!(!tree.store.promote("t-early", &tasks[0].id).unwrap().is_empty());
    assert!(matches!(tree.store.goal_turn("t-early", 1), Ok(GoalTurn::Unscoped)));
    tree.store.prompt_sent("t-early", 1).unwrap();
    tree.end("t-early", &TurnState::Done);
    let page = tree.store.project_goals(&query, false).unwrap();
    let route = &page.goals[0].routes[0];
    assert!(route.sent && route.independent && !route.uncertain);
    assert_eq!(route.link().as_deref(), Some("crowbar-thread://t-early#turn-1"));
    for (archived, excluded) in [(true, false), (false, true), (false, false)] {
        tree.store.archive_thread("t-early", archived).unwrap();
        for history in [false, true] {
            let mut read = query.clone();
            read.goal = history.then(|| goal.clone());
            let unavailable = if excluded { &["t-early"][..] } else { &[] };
            let page = tree.store.read_project_goals(&read, false, &[], unavailable).unwrap();
            let route = &page.goals[0].routes[0];
            assert!(route.sent && route.independent && !route.uncertain);
            assert_eq!(route.link().is_some(), !archived && !excluded);
            assert_eq!(route.label().contains("Unavailable"), archived || excluded);
        }
    }
    tree.store.delete_thread("t-early", 20).unwrap();
    let (saved, _) = tree
        .store
        .change_goal(&correct(&query, &goal, 1), false, GoalActor::Terminal, 21)
        .unwrap();
    let route = &saved.goal.routes[0];
    assert!(route.sent && route.review && route.link().is_none());
    tree.close();
}

#[test]
fn goal_status_correction_rechecks_assignment_links_on_save_and_replay() {
    let (tree, query, [goal, _]) = setup("goal-correction-links");
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let task = tree.give("book", &["t-index"]).remove(0);
    tree.store.prompt_sent("t-index", 1).unwrap();
    tree.end("t-index", &TurnState::Done);
    tree.end("book", &TurnState::Done);
    let change = correct(&query, &goal, 1);
    for archived in [true, false] {
        tree.store.archive_thread("t-index", archived).unwrap();
        let (saved, _) = tree.store.change_goal(&change, false, GoalActor::Terminal, 21).unwrap();
        assert_eq!(saved.replayed, !archived);
        let route = saved
            .goal
            .routes
            .iter()
            .find(|r| r.task.as_ref() == Some(&task))
            .unwrap();
        assert!(route.sent && route.review);
        assert_eq!(route.link().is_some(), !archived);
        assert_eq!(route.label().contains("Unavailable"), archived);
    }
    tree.close();
}

#[test]
fn a_promoted_parent_can_continue_its_own_child_after_the_old_goal_closes() {
    let (tree, query, [goal, _]) = setup("goal-released-child");
    unscoped(&tree);
    let task = assign(&tree, &for_goal(&tree, &goal, 1), "t-parent").unwrap();
    tree.give("t-parent", &["t-child"]);
    tree.end("t-child", &TurnState::Done);
    tree.end("t-parent", &TurnState::Done);
    tree.deliver("t-parent").unwrap();
    tree.end("t-parent", &TurnState::Done);
    assert_eq!(tree.state(&task), "done");
    tree.store
        .change_goal(&stop(&query, &goal, 1), false, GoalActor::Terminal, 25)
        .unwrap();
    assert!(!tree.store.promote("t-parent", &task).unwrap().is_empty());
    assert!(matches!(tree.store.goal_turn("t-parent", 1), Ok(GoalTurn::Closed)));
    tree.store
        .begin_turn("t-parent", None, "Keep reading", None, 26)
        .unwrap();
    let mut next = tree.request("t-parent", 1, &TaskReport::Each);
    next.assignments[0].continue_child = Some("t-child".into());
    tree.store.check_goal_route(&next).unwrap();
    let mut other = tree.request("book", 1, &TaskReport::Each);
    other.assignments[0].continue_child = Some("t-child".into());
    assert!(tree.store.check_goal_route(&other).is_err());
    tree.keep_sessions();
    let mut plan = ordinary("t-child", "full-access");
    if let DelegatePlan::Parent { session_id, .. } = &mut plan {
        *session_id = Some("t-child".into());
    }
    tree.store
        .begin_group(&next, &folder(), &[plan], admission(false, 27))
        .unwrap();
    assert_eq!(tree.last_turn("t-child"), 2);
    assert!(matches!(tree.store.goal_turn("t-child", 2), Ok(GoalTurn::Unscoped)));
    tree.close();
}

#[test]
fn an_unresolved_helper_that_finished_before_this_turn_cannot_own_its_work() {
    let (tree, query, [goal, _]) = setup("goal-ended-helper");
    let other = unscoped(&tree);
    tree.store.conn.execute(
        "INSERT INTO subagents(id,thread_id,turn_number,pending_launch,harness_instance,harness_session_id,title,state,created_at,seq)
         VALUES('helper','book',?1,4,'desk','checking','Check','working',7,20)",
        [other as i64],
    ).unwrap();
    tree.store
        .finish_subagent("book", "helper", &crowbar_protocol::lever::SubagentState::Done, None, 8)
        .unwrap();
    let later = queue(&tree, Some(&message(&goal, 1, "later")));
    tree.end("book", &TurnState::Done);
    let turn = take(&tree, &later).unwrap();
    tree.store.forget_queued(&later.id).unwrap();
    let change = correct(&query, &goal, 1);
    tree.store
        .conn
        .execute_batch(
            "INSERT INTO subagent_acts(id,subagent_id,thread_id,harness_call_id,kind,title,state,seq)
         VALUES('act','helper','book','run','command','Check','background',21);",
        )
        .unwrap();
    assert!(matches!(
        tree.store.route_goal(&change, turn, 26),
        Err(ProjectError::Refused(_))
    ));
    tree.store
        .conn
        .execute("UPDATE subagent_acts SET state='done' WHERE id='act'", [])
        .unwrap();
    tree.store.route_goal(&change, turn, 27).unwrap();
    tree.close();
}

#[test]
fn a_failed_repeat_keeps_the_last_actual_delivery_and_never_labels_uncertain_work_unsent() {
    let (tree, query, [first, _]) = setup("goal-repeated-delivery");
    unscoped(&tree);
    let task = assign(&tree, &for_goal(&tree, &first, 1), "t-confirmed").unwrap();
    assign(&tree, &for_goal(&tree, &first, 1), "t-uncertain").unwrap();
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
    assert!(!tree.store.promote("t-confirmed", &task).unwrap().is_empty());
    let (saved, _) = tree
        .store
        .change_goal(&correct(&query, &first, 1), false, GoalActor::Terminal, 20)
        .unwrap();
    let [maybe, sent] = &saved.goal.routes[..] else {
        panic!("both attempts stay visible")
    };
    assert!(maybe.uncertain && !maybe.sent && maybe.review);
    assert!(maybe.label().contains("May have been sent"));
    assert_eq!(maybe.link().as_deref(), Some("crowbar-thread://t-uncertain#turn-1"));
    assert!(sent.sent && !sent.uncertain && sent.review);
    assert!(sent.independent);
    assert_eq!(sent.link().as_deref(), Some("crowbar-thread://t-confirmed#turn-1"));
    tree.store.delete_thread("t-confirmed", 21).unwrap();
    tree.store.delete_thread("t-uncertain", 22).unwrap();
    let page = tree.store.project_goals(&query, false).unwrap();
    let routes = &page.goals[0].routes;
    assert!(routes[0].uncertain && routes[1].sent);
    assert!(routes.iter().all(|route| route.review && route.link().is_none()));
    tree.close();
}

#[test]
fn the_last_possible_handoff_survives_retries_without_progress_and_child_deletion() {
    let (tree, query, [goal, _]) = setup("goal-attempt");
    unscoped(&tree);
    let task = assign(&tree, &for_goal(&tree, &goal, 1), "t-possible").unwrap();
    tree.store
        .conn
        .execute_batch(
            "UPDATE turns SET state='interrupted',ended_at=16,started_from='{}' WHERE origin='assignment';
         INSERT INTO turns(thread_id,turn_number,message,state,mode,origin,created_at,ended_at,assignment_start)
         SELECT child_thread,2,'Retry','failed',access,'assignment',17,18,'send-again' FROM tasks;
         UPDATE tasks SET child_turn=2,state='failed',ended_at=18;",
        )
        .unwrap();
    assert!(!tree.store.promote("t-possible", &task).unwrap().is_empty());
    let page = tree.store.project_goals(&query, false).unwrap();
    let route = &page.goals[0].routes[0];
    assert!(route.uncertain && !route.sent);
    assert_eq!(route.link().as_deref(), Some("crowbar-thread://t-possible#turn-1"));
    tree.store.delete_thread("t-possible", 19).unwrap();
    let (saved, _) = tree
        .store
        .change_goal(&correct(&query, &goal, 1), false, GoalActor::Terminal, 20)
        .unwrap();
    let route = &saved.goal.routes[0];
    assert!(route.uncertain && route.review && !route.sent && route.link().is_none());
    tree.close();
}

#[test]
fn an_interrupted_goal_message_keeps_its_dispatch_evidence_after_restart() {
    for (attempted, confirmed) in [(false, false), (true, false), (true, true)] {
        let (mut tree, query, [goal, _]) = setup("goal-direct-dispatch");
        let turn = start(&tree, &message(&goal, 1, "send")).unwrap();
        if attempted {
            tree.store.begin_goal_dispatch("book", turn).unwrap();
            assert!(tree.store.begin_goal_dispatch("book", turn).is_err());
        }
        if confirmed {
            tree.store.prompt_sent("book", turn).unwrap();
        }
        tree.reopen();
        let (change, _) = tree
            .store
            .change_goal(&correct(&query, &goal, 1), true, GoalActor::Terminal, 18)
            .unwrap();
        let route = &change.goal.routes[0];
        assert_eq!(route.sent, confirmed);
        assert_eq!(route.uncertain, attempted && !confirmed);
        assert_eq!(route.review, attempted);
        tree.close();
    }
}

#[test]
fn a_turn_inherits_its_choice_across_a_wording_edit_but_cannot_choose_a_stale_revision() {
    let (tree, query, [goal, _]) = setup("goal-inherited-routing");
    start(&tree, &message(&goal, 1, "send")).unwrap();
    let edit = request(
        &query,
        3,
        GoalChange::Edit {
            goal: goal.clone(),
            expected_revision: 1,
            text: "Check references".into(),
            done_when: None,
            stop_when: None,
        },
    );
    tree.store.change_goal(&edit, false, GoalActor::Terminal, 12).unwrap();
    let mut group = for_goal(&tree, &goal, 1);
    assert!(assign(&tree, &group, "t-stale").is_err());
    group.inherited_goal = true;
    assign(&tree, &group, "t-current").unwrap();
    assert_eq!(
        tree.store.project_goals(&query, false).unwrap().goals[0].routes[0].revision,
        1
    );
    tree.store
        .change_goal(&stop(&query, &goal, 2), false, GoalActor::Drawer, 20)
        .unwrap();
    assert!(tree.store.check_goal_route(&group).is_err());
    tree.close();
}

#[test]
fn an_agent_correction_cannot_reassign_an_unresolved_helper_whichever_turn_launched_it() {
    for launched_here in [false, true] {
        let (tree, query, [first, second]) = setup("goal-route-pending");
        let other = start(&tree, &message(&second, 1, "other")).unwrap();
        tree.end("book", &TurnState::Done);
        let current = start(&tree, &message(&first, 1, "replace")).unwrap();
        tree.store.conn.execute(
            "INSERT INTO subagents(id,thread_id,turn_number,pending_launch,harness_instance,harness_session_id,title,state,created_at,seq)
             VALUES('helper','book',?1,4,'desk','checking','Check','working',15,20)",
            [other as i64],
        ).unwrap();
        let change = correct(&query, &first, 1);
        assert!(matches!(
            tree.store.route_goal(&change, current, 16),
            Err(ProjectError::Refused(_))
        ));
        assert_eq!(
            tree.store.routing_source("book", current).unwrap().1,
            Some(work(&first, 1))
        );
        let owner = if launched_here { current } else { other };
        let saved = tree
            .store
            .identify_launch("book", 4, None, Some(owner), |_| false)
            .unwrap();
        assert_eq!(saved[0].1, owner);
        assert_eq!(tree.store.route_goal(&change, current, 17).is_ok(), !launched_here);
        tree.close();
    }
}

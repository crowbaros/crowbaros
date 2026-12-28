use super::*;

#[test]
fn goal_review_result_read_only_delivers_to_the_giving_goal() {
    for reader in ["ordinary", "other", "same"] {
        let (tree, query, [first, second]) = setup("goal-reader");
        let source = start(&tree, &message(&first, 1, "one")).unwrap();
        let task = tree.give("book", &["reader"]).remove(0);
        tree.end("book", &TurnState::Done);
        let turn = match reader {
            "ordinary" => tree
                .store
                .begin_turn("book", None, "A different question", None, 21)
                .unwrap(),
            "other" => start(&tree, &message(&second, 1, "other")).unwrap(),
            _ => start(&tree, &message(&first, 1, "same")).unwrap(),
        };
        tree.end("reader", &TurnState::Done);
        let read = tree.store.result_read("book", &task, turn, true, 22).unwrap();
        assert_eq!(read.is_some(), reader == "same", "{reader}");
        tree.end("book", &TurnState::Done);
        if reader == "same" {
            assert_eq!(tree.delivery(&task), "manual");
            let stale = TaskReturn {
                parent: "book".into(),
                group: tree.group_of(&task),
                turn: source,
                tasks: vec![task.clone()],
                recovered: false,
                cwd: "/tmp".into(),
                instance: "desk".into(),
            };
            tree.store.hold_goal_return(&stale, "goal-access").unwrap();
            assert_eq!(tree.delivery(&task), "manual");
            let page = tree.store.project_goals(&query, false).unwrap();
            assert_eq!(page.goals[0].continuations[0].return_turn, Some(turn));
            assert!(tree.deliver("book").is_none());
        } else {
            let (report, tasks) = tree.deliver("book").unwrap();
            assert_eq!(tasks, [task]);
            let page = tree.store.project_goals(&query, false).unwrap();
            assert_eq!(page.goals[0].scope.as_ref().unwrap().turn, Some(report));
            assert!(page.goals[1].scope.is_none());
        }
        tree.close();
    }
}

#[test]
fn goal_review_a_child_working_after_its_report_stays_in_scope_when_its_one_time_wait_fires() {
    let (tree, query, [first, _]) = setup("goal-child-wait");
    start(&tree, &message(&first, 1, "one")).unwrap();
    let task = tree.give("book", &["reader"]).remove(0);
    let wait = set_wait(&tree, "reader", "once", false);
    tree.end("book", &TurnState::Done);
    tree.end("reader", &TurnState::Done);
    assert_eq!(tree.deliver("book").unwrap().1, [task]);
    tree.end("book", &TurnState::Done);
    let awake = tree.store.begin_wait_turn(&wait, "Notification", 24).unwrap();
    assert!(tree.store.wait(&wait.id).unwrap().is_none());
    let page = tree.store.project_goals(&query, false).unwrap();
    let scope = page.goals[0].scope.as_deref().unwrap();
    assert_eq!((scope.turn, scope.groups, scope.working, scope.waits), (None, 0, 1, 0));
    let (_, stopped) = tree
        .store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 25)
        .unwrap();
    assert!(stopped.turns.iter().any(|at| at.thread == "reader" && at.turn == awake));
    tree.close();
}

fn passed(name: &str) -> (Tree, ProjectGoals, String, WaitRecord) {
    let (tree, query, [goal, _]) = setup(name);
    start(&tree, &message(&goal, 1, "one")).unwrap();
    let wait = set_wait(&tree, "book", "once", false);
    tree.end("book", &TurnState::Done);
    tree.store.hold_waits(Some("book"), "stop", 21).unwrap();
    let passed = tree.store.hold_wait(&wait.id, "passed", 22).unwrap().unwrap();
    (tree, query, goal, passed)
}

#[test]
fn goal_review_a_passed_wait_is_outside_stop_scope_and_allows_finish() {
    let (tree, query, goal, wait) = passed("goal-passed-finish");
    let page = tree.store.project_goals(&query, true).unwrap();
    assert!(page.goals[0].scope.is_none());
    let finish = request(
        &query,
        100,
        GoalChange::Finish {
            goal,
            expected_revision: 1,
        },
    );
    let (receipt, _) = tree.store.change_goal(&finish, true, GoalActor::Drawer, 23).unwrap();
    assert_eq!(receipt.goal.state, GoalState::Finished);
    assert_eq!(tree.store.wait(&wait.id).unwrap().as_ref(), Some(&wait));
    tree.close();
}

#[test]
fn goal_review_goal_stop_preserves_the_reason_a_wait_passed() {
    let (tree, query, goal, wait) = passed("goal-passed-stop");
    let (_, stopped) = tree
        .store
        .change_goal(&stop(&query, &goal, 1), false, GoalActor::Drawer, 23)
        .unwrap();
    assert!(stopped.waits.is_empty());
    assert_eq!(tree.store.wait(&wait.id).unwrap().as_ref(), Some(&wait));
    tree.close();
}

#[test]
fn goal_review_leaving_the_project_preserves_the_reason_a_wait_passed() {
    let (tree, query, _, wait) = passed("goal-passed-move");
    tree.store
        .conn
        .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&query.thread])
        .unwrap();
    assert!(tree.store.project_goals(&query, true).is_err());
    assert_eq!(tree.store.wait(&wait.id).unwrap().as_ref(), Some(&wait));
    tree.close();
}

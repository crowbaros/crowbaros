use super::*;
use crowbar_protocol::lever::{
    ChangeGoal, GOAL_VERSION, GoalActor, GoalChange, GoalChangeKind, GoalRevision, GoalState, MAX_GOAL_BYTES,
    ProjectGoals,
};
use proptest::prelude::*;

const MESSAGE: &str = "Check references and prepare two endings";

fn conversation(store: &Store, thread: &str, message: &str) -> ProjectGoals {
    store
        .conn
        .execute_batch("INSERT OR IGNORE INTO projects(id,name) VALUES ('p-book','Book')")
        .unwrap();
    let turn = store
        .begin_turn_with_attachments(
            thread,
            Some(NewThread {
                project: Some(&ThreadProject::Chosen("p-book".into())),
                title: "Book",
                cwd: "/work",
                harness_instance: "desk",
                harness_name: "Desk",
                mode: STARTING_MODE,
            }),
            message,
            None,
            TurnAttachments {
                from_person: true,
                conversation: Some(&ConversationSend {
                    project: "p-book".into(),
                    key: None,
                    digest: [0; 32],
                }),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    store.finish_turn(thread, turn, &TurnState::Done, None, 2).unwrap();
    ProjectGoals {
        version: GOAL_VERSION,
        project: "p-book".into(),
        thread: thread.into(),
        goal: None,
        after: None,
        request: None,
    }
}

fn request(query: &ProjectGoals, key: usize, change: GoalChange) -> ChangeGoal {
    ChangeGoal {
        version: GOAL_VERSION,
        project: query.project.clone(),
        thread: query.thread.clone(),
        key: format!("{key:032x}"),
        change,
    }
}

fn add(text: &str) -> GoalChange {
    GoalChange::Add {
        turn: 1,
        text: text.into(),
        done_when: Some("Printed".into()),
        stop_when: None,
    }
}

#[derive(Clone, Debug)]
enum Step {
    Add,
    Edit,
    Stale,
    Finish,
    Reopen,
    Replay,
    Restart,
    Delete,
}

fn step() -> impl Strategy<Value = (Step, usize, bool, bool)> {
    let action = prop_oneof![
        4 => Just(Step::Add),
        4 => Just(Step::Edit),
        2 => Just(Step::Stale),
        2 => Just(Step::Finish),
        2 => Just(Step::Reopen),
        3 => Just(Step::Replay),
        2 => Just(Step::Restart),
        1 => Just(Step::Delete),
    ];
    (action, any::<usize>(), any::<bool>(), any::<bool>())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn only_accepted_goal_changes_append_to_their_own_history_until_deletion(
        steps in proptest::collection::vec(step(), 1..32)
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = database_in(dir.path());
        let mut store = Store::open(&path, 1).unwrap();
        let mut query = conversation(&store, "first", MESSAGE);
        let mut histories: Vec<Vec<GoalRevision>> = Vec::new();
        let mut accepted: Vec<(ChangeGoal, GoalRevision)> = Vec::new();
        for (key, (action, pick, terminal, idle)) in steps.into_iter().enumerate() {
            let actor = if terminal { GoalActor::Terminal } else { GoalActor::Drawer };
            let now = 3 + key as i64 / 3;
            let text = format!("Chapter {key} — résumé");
            match action {
                Step::Restart => {
                    store.close().unwrap();
                    store = Store::open(&path, now).unwrap();
                }
                Step::Delete => {
                    store.delete_thread(&query.thread, now).unwrap();
                    prop_assert!(store.project_goals(&query, true).is_err());
                    query = conversation(&store, &format!("new-{key}"), MESSAGE);
                    for (mut old, revision) in accepted.drain(..) {
                        prop_assert!(store.change_goal(&old, true, actor.clone(), now).is_err());
                        old.thread.clone_from(&query.thread);
                        prop_assert!(store.change_goal(&old, true, actor.clone(), now).is_err());
                        let history = ProjectGoals { goal: Some(revision.goal), ..query.clone() };
                        prop_assert!(store.project_goals(&history, true).is_err());
                    }
                    histories.clear();
                }
                Step::Replay if !accepted.is_empty() => {
                    let (original, revision) = &accepted[pick % accepted.len()];
                    let again = store.change_goal(original, idle, actor.clone(), now).unwrap();
                    prop_assert!(again.replayed);
                    prop_assert_eq!(&again.goal, revision);
                    let changed = ChangeGoal { change: add(&text), ..original.clone() };
                    prop_assert!(store.change_goal(&changed, idle, actor, now).is_err());
                }
                Step::Add => {
                    let change = request(&query, key, add(&text));
                    let saved = store.change_goal(&change, idle, actor.clone(), now).unwrap();
                    prop_assert!(!saved.replayed);
                    prop_assert!(histories.iter().all(|h| h[0].goal != saved.goal.goal));
                    let expected = GoalRevision {
                        goal: saved.goal.goal, turn: 1, source: MESSAGE.into(), revision: 1, text,
                        done_when: Some("Printed".into()), stop_when: None, state: GoalState::Open,
                        actor, change: GoalChangeKind::Add, changed: now,
                    };
                    accepted.push((change, expected.clone()));
                    histories.push(vec![expected]);
                }
                Step::Replay => {}
                _ if histories.is_empty() => {}
                _ => {
                    let at = pick % histories.len();
                    let mut next = histories[at].last().unwrap().clone();
                    let goal = next.goal.clone();
                    let expected_revision = next.revision;
                    let open = next.state == GoalState::Open;
                    let (change, valid) = match action {
                        Step::Edit | Step::Stale => {
                            let stale = matches!(action, Step::Stale);
                            next.text.clone_from(&text);
                            next.change = GoalChangeKind::Edit;
                            next.stop_when = terminal.then_some("On error".into());
                            (GoalChange::Edit {
                                goal, expected_revision: expected_revision + u64::from(stale),
                                text, done_when: None,
                                stop_when: Some(next.stop_when.clone().unwrap_or_default()),
                            }, open && !stale)
                        }
                        Step::Finish => {
                            next.change = GoalChangeKind::Finish;
                            next.state = GoalState::Finished;
                            (GoalChange::Finish { goal, expected_revision }, open && idle)
                        }
                        Step::Reopen => {
                            next.change = GoalChangeKind::Reopen;
                            next.state = GoalState::Open;
                            (GoalChange::Reopen { goal, expected_revision }, !open && idle)
                        }
                        _ => unreachable!(),
                    };
                    let change = request(&query, key, change);
                    let result = store.change_goal(&change, idle, actor.clone(), now);
                    if valid {
                        next.revision += 1;
                        next.changed = now;
                        next.actor = actor;
                        let saved = result.unwrap();
                        prop_assert!(!saved.replayed);
                        prop_assert_eq!(&saved.goal, &next);
                        accepted.push((change, next.clone()));
                        histories[at].push(next);
                    } else {
                        prop_assert!(result.is_err());
                    }
                }
            }
            let page = store.project_goals(&query, idle).unwrap();
            prop_assert_eq!(page.idle, idle);
            prop_assert_eq!(page.goals.len(), histories.len());
            for (goal, history) in page.goals.iter().zip(&histories) {
                prop_assert_eq!(goal, history.last().unwrap());
                let lookup = ProjectGoals { goal: Some(goal.goal.clone()), ..query.clone() };
                prop_assert_eq!(&store.project_goals(&lookup, idle).unwrap().goals, history);
            }
        }
    }
}

#[test]
fn failed_saves_leave_no_receipt_or_goal_and_only_a_persons_turn_can_be_a_source() {
    let store = store_in_temp("goal-rollback");
    let query = conversation(&store, "book", MESSAGE);
    let next = store
        .begin_turn_with_attachments("book", None, "Report", None, TurnAttachments::default(), 3)
        .unwrap();
    let mut change = request(&query, 1, add("Check references"));
    if let GoalChange::Add { turn, .. } = &mut change.change {
        *turn = next;
    }
    assert!(store.change_goal(&change, true, GoalActor::Terminal, 4).is_err());
    for bad in [
        "   ",
        "hidden\u{202e}mark",
        "escape\x1b",
        &"a".repeat(MAX_GOAL_BYTES + 1),
    ] {
        change.change = add(bad);
        assert!(store.change_goal(&change, true, GoalActor::Terminal, 4).is_err());
    }
    change.change = add("Check references");
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_before_save BEFORE INSERT ON goal_revisions
        BEGIN SELECT RAISE(ABORT, 'storage failed'); END;",
        )
        .unwrap();
    assert!(store.change_goal(&change, true, GoalActor::Terminal, 4).is_err());
    store.conn.execute_batch("DROP TRIGGER fail_before_save").unwrap();
    let saved = store.change_goal(&change, true, GoalActor::Terminal, 4).unwrap();
    let page = store.project_goals(&query, true).unwrap();
    assert!(!page.idle);
    assert_eq!(page.latest.unwrap().turn, 1);
    assert_eq!(page.goals, [saved.goal.clone()]);
    change = request(
        &query,
        2,
        GoalChange::Finish {
            goal: saved.goal.goal,
            expected_revision: 1,
        },
    );
    assert!(store.change_goal(&change, true, GoalActor::Drawer, 4).is_err());
    store.finish_turn("book", next, &TurnState::Stopped, None, 5).unwrap();
    assert_eq!(
        store.project_goals(&query, true).unwrap().goals[0].state,
        GoalState::Open
    );
    assert_eq!(
        store
            .change_goal(&change, true, GoalActor::Drawer, 6)
            .unwrap()
            .goal
            .state,
        GoalState::Finished
    );
}

#[test]
fn pages_keep_creation_and_revision_order_even_with_equal_times_and_long_sources() {
    let store = store_in_temp("goal-pages");
    let mut query = conversation(&store, "book", &"文".repeat(MAX_GOAL_BYTES));
    let mut goals = Vec::new();
    for index in 0..36 {
        let change = request(&query, index, add(&format!("Review {index}")));
        let saved = store.change_goal(&change, true, GoalActor::Drawer, 3).unwrap();
        assert_eq!(saved.goal.source, format!("{}…", "文".repeat(256)));
        goals.push(saved.goal);
    }
    let mut revisions = vec![goals[0].clone()];
    for index in 1..36 {
        let change = request(
            &query,
            index + 36,
            GoalChange::Edit {
                goal: goals[0].goal.clone(),
                expected_revision: index as u64,
                text: format!("Print {index}"),
                done_when: None,
                stop_when: None,
            },
        );
        let saved = store.change_goal(&change, true, GoalActor::Terminal, 3).unwrap();
        goals[0] = saved.goal.clone();
        revisions.push(saved.goal);
    }
    for (goal, expected) in [(None, goals), (Some(revisions[0].goal.clone()), revisions)] {
        query.goal = goal;
        query.after = None;
        let page = store.project_goals(&query, true).unwrap();
        let source = page.latest.unwrap();
        assert!(source.shortened);
        assert_eq!(source.message, "文".repeat(MAX_GOAL_BYTES / 3));
        assert!(page.next.is_some());
        query.after = page.next;
        let tail = store.project_goals(&query, true).unwrap();
        assert!(tail.next.is_none());
        assert_eq!([page.goals, tail.goals].concat(), expected);
    }
}

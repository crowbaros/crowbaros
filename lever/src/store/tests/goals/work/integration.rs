use super::*;
use crowbar_protocol::lever::GoalAttention;

fn durability(store: &Store) -> i64 {
    store
        .conn
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap()
}

fn linked_store() -> (Store, ProjectGoals, String, i64) {
    let store = store_in_temp("goal-integration-sync");
    let query = conversation(&store, "book", MESSAGE);
    let create = request(&query, 1, add("Check the book"));
    let id = store
        .change_goal(&create, true, GoalActor::Terminal, 3)
        .unwrap()
        .0
        .goal
        .goal;
    let goal = store.integration_goal(&query.project, &id).unwrap();
    let normal = durability(&store);
    store
        .conn
        .execute_batch(
            "CREATE TEMP TABLE commits(kind TEXT,level INTEGER);
         CREATE TEMP TRIGGER record_link BEFORE INSERT ON goal_integrations
         BEGIN
            INSERT INTO commits SELECT 'link',synchronous FROM pragma_synchronous;
         END;
         CREATE TEMP TRIGGER record_revision BEFORE INSERT ON goal_revisions
         WHEN EXISTS (SELECT 1 FROM goal_integrations WHERE goal=NEW.goal)
         BEGIN
            INSERT INTO commits SELECT 'revision',synchronous FROM pragma_synchronous;
         END;",
        )
        .unwrap();
    store.link_goal_application(&query.project, "i-book", &goal).unwrap();
    assert_eq!(durability(&store), normal);
    (store, query, id, normal)
}

fn require_full(store: &Store, kind: &str) {
    let level: i64 = store
        .conn
        .query_row("SELECT level FROM commits WHERE kind=?1", [kind], |row| row.get(0))
        .unwrap();
    assert!(
        level >= 2,
        "{kind} was committed with synchronous={level} before the separate recovery journal could use it"
    );
}

#[test]
fn goal_integration_the_point_link_is_durable_before_authorizing_destination_writes() {
    let (store, query, id, normal) = linked_store();
    let goal = store.integration_goal(&query.project, &id).unwrap();
    assert_eq!(
        store.applied_goal(&query.project, "i-book").unwrap().as_ref(),
        Some(&goal)
    );
    assert!(store.link_goal_application(&query.project, "i-book", &goal).is_err());
    assert_eq!(durability(&store), normal);
    require_full(&store, "link");
}

#[test]
fn goal_integration_inspections_bound_recent_selections_without_truncating_retention() {
    use crate::project::recovery::integration::RECENT_APPLICATIONS;

    let (store, _, goal, _) = linked_store();
    let added = RECENT_APPLICATIONS + 2;
    store
        .conn
        .execute(
            "WITH RECURSIVE points(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM points WHERE n<?1)
         INSERT INTO goal_integrations(point,goal,revision) SELECT 'i-'||n,?2,1 FROM points",
            rusqlite::params![added as i64, goal],
        )
        .unwrap();
    let recent = store.goal_application_points(Some(&goal)).unwrap();
    assert_eq!(recent.len(), RECENT_APPLICATIONS + 1);
    assert_eq!(recent[0], format!("i-{added}"));
    assert_eq!(recent[RECENT_APPLICATIONS], "i-2");
    let retained = store.goal_application_points(None).unwrap();
    assert_eq!(retained.len(), added + 1);
    assert!(retained.iter().any(|point| point == "i-book"));
}

#[test]
fn goal_integration_only_revisions_with_recovery_links_require_full_sync() {
    let (store, query, linked, normal) = linked_store();
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER record_unlinked BEFORE INSERT ON goal_revisions
         WHEN NOT EXISTS (SELECT 1 FROM goal_integrations WHERE goal=NEW.goal)
         BEGIN
            INSERT INTO commits SELECT NEW.action,synchronous FROM pragma_synchronous;
         END;",
        )
        .unwrap();
    let another = request(&query, 2, add("Read the index"));
    let goal = store
        .change_goal(&another, true, GoalActor::Terminal, 4)
        .unwrap()
        .0
        .goal
        .goal;
    let change = |key, op| {
        store
            .change_goal(&request(&query, key, op), true, GoalActor::Drawer, 5)
            .unwrap()
    };
    change(
        3,
        GoalChange::Stop {
            goal: goal.clone(),
            expected_revision: 1,
        },
    );
    change(
        4,
        GoalChange::Resume {
            goal,
            expected_revision: 2,
        },
    );
    change(
        5,
        GoalChange::Stop {
            goal: linked,
            expected_revision: 1,
        },
    );
    let levels = store
        .conn
        .prepare("SELECT kind,level FROM commits WHERE kind NOT IN ('revision','link') ORDER BY rowid")
        .unwrap()
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        levels,
        ["add", "stop", "resume"].map(|action| (action.to_owned(), normal))
    );
    require_full(&store, "revision");
    assert_eq!(durability(&store), normal);
}

#[test]
fn goal_integration_a_linked_revision_is_durable_before_a_check_can_record_it() {
    let (store, query, goal, normal) = linked_store();
    let edit = request(
        &query,
        2,
        GoalChange::Edit {
            goal,
            expected_revision: 1,
            text: "Check the map too".into(),
            done_when: None,
            stop_when: None,
        },
    );
    store.change_goal(&edit, true, GoalActor::Drawer, 4).unwrap();
    let linked = store.applied_goal(&query.project, "i-book").unwrap().unwrap();
    assert_eq!((linked.revision, linked.current_revision), (1, 2));
    assert_eq!(durability(&store), normal);
    assert!(store.link_goal_application(&query.project, "i-stale", &linked).is_err());
    assert_eq!(durability(&store), normal);
    require_full(&store, "revision");
}

#[test]
fn goal_integration_only_work_from_the_current_generation_calls_for_review() {
    for with_turn in [false, true] {
        check_review(with_turn, |goal| {
            vec![
                GoalChange::Finish {
                    goal: goal.clone(),
                    expected_revision: 1,
                },
                GoalChange::Reopen {
                    goal,
                    expected_revision: 2,
                },
            ]
        });
        check_review(with_turn, |goal| {
            vec![
                GoalChange::Stop {
                    goal: goal.clone(),
                    expected_revision: 1,
                },
                GoalChange::Resume {
                    goal,
                    expected_revision: 2,
                },
            ]
        });
        check_review(with_turn, |goal| {
            vec![GoalChange::Correct {
                goal,
                expected_revision: 1,
                text: "Compare the maps of the harbor".into(),
                done_when: None,
                stop_when: None,
            }]
        });
    }
}

fn check_review(with_turn: bool, changes: impl FnOnce(String) -> Vec<GoalChange>) {
    let (mut tree, query, [id, other]) = setup("goal-point-generation");
    if with_turn {
        start(&tree, &message(&id, 1, "previous")).unwrap();
        tree.end("book", &TurnState::Done);
    }
    for (goal, point) in [(&id, "i-map"), (&other, "i-text")] {
        let selection = tree.store.integration_goal(&query.project, goal).unwrap();
        tree.store
            .link_goal_application(&query.project, point, &selection)
            .unwrap();
    }
    let changes = changes(id.clone());
    let revision = changes.len() as u64 + 1;
    let edit = GoalChange::Edit {
        goal: other.clone(),
        expected_revision: 1,
        text: "Include both maps".into(),
        done_when: None,
        stop_when: None,
    };
    for (i, change) in std::iter::once(edit).chain(changes).enumerate() {
        tree.store
            .change_goal(
                &request(&query, i + 3, change),
                true,
                GoalActor::Terminal,
                12 + i as i64,
            )
            .unwrap();
    }
    tree.reopen();
    let page = tree.store.project_goals(&query, true).unwrap();
    let edited = &page.status[&other];
    assert_eq!(edited.kind, GoalAttention::Review, "{edited:?}");
    assert!(edited.next.contains("Compare"), "{edited:?}");
    let fresh = &page.status[&id];
    let point = fresh.integration.as_ref().unwrap();
    assert_eq!((point.point.as_str(), point.revision), ("i-map", 1));
    assert_eq!(fresh.kind, GoalAttention::Waiting, "{fresh:?}");
    let selected = tree.store.integration_goal(&query.project, &id).unwrap();
    tree.store
        .link_goal_application(&query.project, "i-new", &selected)
        .unwrap();
    let page = tree.store.project_goals(&query, true).unwrap();
    assert_eq!(page.status[&id].kind, GoalAttention::Review);
    assert_eq!(page.status[&id].integration.as_ref().unwrap().revision, revision);
    tree.close();
}

#[test]
fn goal_integration_a_later_unsuccessful_turn_needs_attention_without_losing_the_point() {
    for (state, reason) in [
        (TurnState::Failed, "failed"),
        (TurnState::Interrupted, "interrupted"),
        (TurnState::Stopped, "stopped"),
    ] {
        let (tree, query, [id, _]) = setup("goal-integration-attention");
        let goal = tree.store.integration_goal(&query.project, &id).unwrap();
        start(&tree, &message(&id, 1, "earlier")).unwrap();
        tree.end("book", &state);
        tree.store
            .link_goal_application(&query.project, "i-book", &goal)
            .unwrap();
        let applied = tree.store.project_goals(&query, true).unwrap();
        assert_eq!(applied.status[&id].kind, GoalAttention::Review, "{applied:?}");
        let later = start(&tree, &message(&id, 1, "later")).unwrap();
        tree.end("book", &state);
        let page = tree.store.project_goals(&query, true).unwrap();
        let status = &page.status[&id];
        assert_eq!(status.integration.as_ref().unwrap().point, "i-book");
        assert_eq!(status.result.as_ref().unwrap().turn, later);
        assert_eq!(status.kind, GoalAttention::Waiting, "{status:?}");
        assert!(status.next.contains(reason), "{status:?}");
        tree.close();
    }
}

use super::*;
use crowbar_protocol::lever::ProjectCapacity;

fn projects() -> Store {
    let store = store_for("projects");
    for id in ["main", "chapter", "index", "other"] {
        begin_thread(&store, id, id);
    }
    store
        .conn
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES ('book','Book'),('art','Art');
         UPDATE threads SET project_state='chosen',project_id=CASE WHEN id='other' THEN 'art' ELSE 'book' END;",
        )
        .unwrap();
    store
}

fn one(parent: &str, key: &str) -> DelegateGroup {
    request(parent, key, &TaskReport::Each, &[&[]])
}

fn queue(store: &Store, request: &DelegateGroup) -> TaskSummary {
    let plan = DelegatePlan::Waits {
        access: LIMITED,
        mode: limited("any", LIMITED).mode(),
        carries_tools: false,
        allowed: true,
        why: None,
        copy: None,
    };
    let admission = Admission {
        project_limit: 1,
        ..admission(true, 15)
    };
    let (receipt, tasks) = store.begin_group(request, &folder(), &[plan], admission).unwrap();
    let task = tasks.into_iter().next().unwrap();
    assert!(task.waits_to_start());
    assert_eq!(task.project_limit, Some(1));
    assert_eq!(receipt.tasks[0].task, task.id);
    assert!(matches!(&receipt.tasks[0].outcome, DelegateOutcome::Waits {
        project_limit: Some(1), after, ..
    } if after.is_empty()));
    task
}

#[test]
fn project_places_are_shared_across_parents_and_cannot_be_taken_twice() {
    let store = projects();
    let cap = |project| store.project_capacity(project, 1).unwrap();
    let first = give(&store, &one("main", "first"), LIMITED).unwrap().1.remove(0);
    let next = one("chapter", "next");
    let late = one("index", "late");
    let denied = |request: &DelegateGroup| {
        let admission = Admission {
            project_limit: 1,
            ..admission(true, 16)
        };
        store
            .begin_group(request, &folder(), &plans(request, LIMITED), admission)
            .is_err()
    };
    assert!(denied(&next));
    assert!(store.prior_group(&next).unwrap().is_none());
    let second = queue(&store, &next);
    let third = queue(&store, &late);
    assert_eq!(
        cap("book"),
        ProjectCapacity {
            limit: 1,
            active: 1,
            queued: 2
        }
    );
    assert_eq!(cap("art").available(), 1);
    let art = give(&store, &one("other", "art"), LIMITED).unwrap().1.remove(0);
    assert!(art.child.is_some());
    assert_eq!(cap("art").active, 1);
    assert_eq!(store.places_taken("chapter").unwrap().parent, 1);
    let due = store.due_tasks().unwrap();
    assert_eq!(
        due.iter().map(|row| &row.task.id).collect::<Vec<_>>(),
        [&second.id, &third.id]
    );
    assert!(
        due.iter()
            .all(|row| row.allowed && row.project.as_deref() == Some("book"))
    );
    let launch = |id: &str| store.begin_waiting(id, &limited("chosen", LIMITED), 24, 1).unwrap();
    assert!(launch(&second.id).is_none());
    end(&store, &first, &TurnState::Done, 20).unwrap();
    assert!(denied(&one("main", "cut-in")));
    let cancelled = store.cancel_waiting(&second.id, 21).unwrap();
    assert_eq!(cancelled.len(), 1);
    assert!(store.cancel_waiting(&second.id, 22).unwrap().is_empty());
    assert!(launch(&second.id).is_none());
    let (owner, started) = launch(&third.id).unwrap();
    assert_eq!(owner, "index");
    assert_eq!(started.id, third.id);
    assert!(!started.unstarted());
    assert!(launch(&third.id).is_none());
    assert!(store.cancel_waiting(&third.id, 25).unwrap().is_empty());
    assert_eq!(
        cap("book"),
        ProjectCapacity {
            limit: 1,
            active: 1,
            queued: 0
        }
    );
    assert_eq!(cap("art").active, 1);
    let (prior, same) = store.prior_group(&late).unwrap().unwrap();
    assert!(same);
    assert_eq!(prior.tasks[0].task, third.id);
    assert!(matches!(&prior.tasks[0].outcome, DelegateOutcome::Started { child, .. } if child == "chosen"));
    discard(store);
}

#[test]
fn a_restart_keeps_the_reason_key_and_order_and_rechecks_project_identity_before_starting() {
    let store = projects();
    give(&store, &one("main", "first"), PARENT).unwrap();
    let next = one("chapter", "next");
    let waiting = queue(&store, &next);
    let later = queue(&store, &one("index", "later"));
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 31).unwrap();
    let (prior, same) = store.prior_group(&next).unwrap().unwrap();
    assert!(same);
    assert_eq!(prior.tasks[0].task, waiting.id);
    assert!(matches!(
        prior.tasks[0].outcome,
        DelegateOutcome::Waits {
            project_limit: Some(1),
            ..
        }
    ));
    let mut changed = next;
    changed.assignments[0].brief.push('!');
    assert!(!store.prior_group(&changed).unwrap().unwrap().1);
    let due = store.due_tasks().unwrap();
    assert_eq!(
        due.iter().map(|row| &row.task.id).collect::<Vec<_>>(),
        [&waiting.id, &later.id]
    );
    store
        .conn
        .execute("UPDATE threads SET project_id='art' WHERE id='chapter'", [])
        .unwrap();
    let plan = limited("late", LIMITED);
    assert!(store.begin_waiting(&waiting.id, &plan, 32, 1).unwrap().is_none());
    store.not_started(&waiting.id, "The project changed.", 33).unwrap();
    let ended = store.group_tasks("chapter", &waiting.group).unwrap().remove(0);
    assert!(ended.never_started());
    assert_eq!(ended.error.as_deref(), Some("The project changed."));
    assert!(store.begin_waiting(&later.id, &plan, 34, 1).unwrap().is_some());
    assert!(store.begin_waiting(&later.id, &plan, 35, 1).unwrap().is_none());
    assert_eq!(store.project_capacity("book", 1).unwrap().active, 1);
    discard(store);
}

#[test]
fn a_saved_order_needs_a_project_place_when_it_is_due_even_without_a_group_tag() {
    let store = projects();
    let ordered = request("main", "ordered", &TaskReport::Group, &[&[], &[1]]);
    let (_, tasks) = give(&store, &ordered, PARENT).unwrap();
    store
        .conn
        .execute("DELETE FROM meta WHERE key='task_project:'||?1", [&tasks[0].group])
        .unwrap();
    let waiting = queue(&store, &one("chapter", "queued"));
    store.stop_tasks(Some("chapter"), Some(1), Some(1)).unwrap();
    assert!(
        store
            .begin_waiting(&waiting.id, &limited("never", LIMITED), 20, 1)
            .unwrap()
            .is_none()
    );
    let active = give(&store, &one("index", "current"), LIMITED).unwrap().1.remove(0);
    assert_eq!(store.project_capacity("book", 1).unwrap().queued, 0);
    end(&store, &tasks[0], &TurnState::Done, 21).unwrap();
    let old = store.due_task(&tasks[1].id).unwrap().unwrap();
    assert_eq!(old.project.as_deref(), Some("book"));
    assert!(old.task.project_limit.is_none());
    assert_eq!(
        store.project_capacity("book", 1).unwrap(),
        ProjectCapacity {
            limit: 1,
            active: 1,
            queued: 1
        }
    );
    assert!(
        store
            .begin_waiting(&old.task.id, &started("early", PARENT), 22, 1)
            .unwrap()
            .is_none()
    );
    store.queue_project_wait(&old.task.id, "book", 1).unwrap();
    store
        .conn
        .execute("UPDATE threads SET project_id='art' WHERE id='main'", [])
        .unwrap();
    end(&store, &active, &TurnState::Done, 23).unwrap();
    assert!(
        store
            .begin_waiting(&old.task.id, &started("wrong", PARENT), 23, 1)
            .unwrap()
            .is_none()
    );
    store
        .conn
        .execute("UPDATE threads SET project_id='book' WHERE id='main'", [])
        .unwrap();
    assert_eq!(store.project_capacity("book", 1).unwrap().available(), 0);
    assert!(
        store
            .begin_waiting(&old.task.id, &started("original", PARENT), 24, 1)
            .unwrap()
            .is_some()
    );
    discard(store);
}

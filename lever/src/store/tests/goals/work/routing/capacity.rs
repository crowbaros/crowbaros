use super::*;
use crate::observation::Observation;
use crowbar_protocol::lever::{DelegationSettings, ProjectLimitSource, StartNeed, project_wait};

fn waiting() -> DelegatePlan {
    let run = ordinary("child", "full-access");
    DelegatePlan::Waits {
        access: run.access(),
        mode: run.mode(),
        carries_tools: run.carries_tools(),
        allowed: true,
        why: None,
        copy: None,
    }
}

fn occupied(tree: &Tree) -> String {
    tree.store
        .conn
        .execute(
            "UPDATE threads SET project_state='chosen',project_id='p-book' WHERE id='top'",
            [],
        )
        .unwrap();
    tree.give("top", &["index"]).remove(0)
}

fn one_place() -> Admission {
    Admission {
        project_limit: 1,
        ..admission(false, 12)
    }
}

#[test]
fn project_capacity_keeps_the_full_queue_order_and_reserves_detail_for_goals() {
    let (tree, query, [goal, _]) = setup("goal-place-detail");
    unscoped(&tree);
    let running = occupied(&tree);
    let mut admitted = vec![running];
    for index in 1..=33 {
        let parent = format!("parent-{index}");
        begin_thread(&tree.store, &parent, "Read");
        tree.store
            .conn
            .execute(
                "UPDATE threads SET project_state='chosen',project_id='p-book' WHERE id=?1",
                [&parent],
            )
            .unwrap();
        let group = tree.request(&parent, 1, &TaskReport::Each);
        let (_, tasks) = tree
            .store
            .begin_group(&group, &folder(), &[waiting()], one_place())
            .unwrap();
        admitted.push(tasks[0].id.clone());
    }
    let (_, tasks) = tree
        .store
        .begin_group(&for_goal(&tree, &goal, 1), &folder(), &[waiting()], one_place())
        .unwrap();
    let settings = DelegationSettings {
        per_project: 1,
        ..Default::default()
    };
    let queue = tree.store.project_queue(&query.project, Some(&settings), &[]).unwrap();
    assert_eq!((queue.running, queue.waiting, queue.omitted()), (1, 34, 2));
    assert!(queue.for_goal(None).map(|row| &row.task).eq(&admitted[..32]));
    let row = queue.for_goal(Some(&goal)).next().unwrap();
    assert_eq!(row.task, tasks[0].id);
    assert_eq!(row.position, Some(34));
    assert_eq!(row.waiting_for, Some(project_wait(1)));
    tree.close();
}

#[test]
fn project_capacity_keeps_the_place_without_exposing_a_parent_that_is_no_longer_visible() {
    let (tree, query, _) = setup("goal-place-visibility");
    let task = occupied(&tree);
    let read = || {
        tree.store
            .project_queue(&query.project, Some(&DelegationSettings::default()), &[])
            .unwrap()
    };
    assert_eq!(read().tasks[0].task, task);
    let held = tree.store.project_queue(&query.project, None, &["top"]).unwrap();
    assert_eq!((held.running, held.omitted()), (1, 1));
    assert!(held.tasks.is_empty());
    tree.store
        .conn
        .execute("INSERT INTO projects(id,name) VALUES ('p-other','Other')", [])
        .unwrap();
    for change in [
        "UPDATE threads SET project_id='p-other' WHERE id='top'",
        "UPDATE threads SET project_id='p-book',archived=1 WHERE id='top'",
        "UPDATE threads SET archived=0,project_choices='p-book,p-other' WHERE id='top'",
        "UPDATE threads SET project_choices=NULL,project_state='unavailable' WHERE id='top'",
        "UPDATE threads SET project_state='pending' WHERE id='top'",
        "UPDATE threads SET project_state='chosen' WHERE id='top';
         INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd) VALUES('top','book',1,'i','/w')",
    ] {
        tree.store.conn.execute_batch(change).unwrap();
        let queue = read();
        assert_eq!((queue.running, queue.waiting, queue.omitted()), (1, 0, 1), "{change}");
        assert!(queue.tasks.is_empty());
        assert_eq!(tree.store.project_capacity(&query.project, 1).unwrap().active, 1);
        assert_eq!(tree.store.project_queue("p-other", None, &[]).unwrap().running, 0);
    }
    tree.store
        .conn
        .execute("UPDATE thread_sides SET independent=1 WHERE child='top'", [])
        .unwrap();
    assert_eq!(read().tasks[0].task, task);
    tree.close();
}

#[test]
fn the_project_counts_admitted_work_once_and_only_ranks_ready_starts() {
    let (tree, query, [references, ending]) = setup("goals-project-places");
    unscoped(&tree);
    let running = occupied(&tree);
    let mut group = tree.request("book", 3, &TaskReport::Group);
    group.goal = Some(work(&references, 1));
    group.assignments[0].purpose = Some("Read citations".into());
    group.assignments[1].after = vec![1];
    let refused = DelegatePlan::Refused {
        access: DelegateAccess::Parent,
        reason: "Unavailable".into(),
    };
    let (_, tasks) = tree
        .store
        .begin_group(&group, &folder(), &[waiting(), waiting(), refused], one_place())
        .unwrap();
    let other = for_goal(&tree, &ending, 1);
    let (_, last) = tree
        .store
        .begin_group(&other, &folder(), &[waiting()], one_place())
        .unwrap();
    let mut settings = DelegationSettings {
        per_project: 1,
        ..Default::default()
    };
    let status = |settings: &DelegationSettings| {
        let queue = tree.store.project_queue(&query.project, Some(settings), &[]).unwrap();
        let budget = tree
            .store
            .project_capacity(&query.project, queue.limit.unwrap())
            .unwrap();
        assert_eq!(queue.running, budget.active);
        assert_eq!(
            queue.tasks.iter().filter(|row| row.position.is_some()).count(),
            budget.queued
        );
        queue
    };
    let queue = status(&settings);
    assert_eq!((queue.running, queue.waiting, queue.limit), (1, 3, Some(1)));
    assert_eq!(queue.source, ProjectLimitSource::Default);
    assert_eq!(queue.for_goal(None).next().unwrap().task, running);
    let rows: Vec<_> = queue.for_goal(Some(&references)).collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].revision, Some(1));
    assert_eq!(rows[0].position, Some(1));
    assert_eq!(rows[0].waiting_for, Some(project_wait(1)));
    assert_eq!(rows[1].position, None);
    assert_eq!(rows[1].waiting_for.as_deref(), Some("Waits for “Read citations”"));
    assert_eq!(queue.for_goal(Some(&ending)).next().unwrap().position, Some(2));
    let page = tree.store.project_goals(&query, false).unwrap();
    let route = &page.goals[0].routes[2];
    assert_eq!(route.task.as_ref(), Some(&tasks[2].id));
    assert!(route.label().starts_with("Refused"));
    assert!(!queue.tasks.iter().any(|row| row.task == tasks[2].id));

    settings.project_limits.insert(query.project.clone(), 1);
    assert_eq!(status(&settings).source, ProjectLimitSource::Project);
    tree.store
        .set_start_needs(&[(tasks[0].id.clone(), StartNeed::Unlock)].into())
        .unwrap();
    let held = status(&settings);
    assert_eq!(held.tasks[1].waiting_for.as_deref(), StartNeed::Unlock.sentence());
    assert_eq!(held.tasks[1].position, None);
    assert_eq!(held.tasks[3].task, last[0].id);
    assert_eq!(held.tasks[3].position, Some(1));
    tree.store.set_start_needs(&Default::default()).unwrap();
    settings.project_limits.insert(query.project.clone(), 2);
    let raised = status(&settings);
    assert_eq!(raised.tasks[3].waiting_for, Some(project_wait(2)));
    assert_ne!(raised.tasks[1].waiting_for, Some(project_wait(1)));
    let unavailable = tree.store.project_queue(&query.project, None, &[]).unwrap();
    assert_eq!(unavailable.source, ProjectLimitSource::Unavailable);
    assert_eq!(unavailable.limit, None);
    assert!(unavailable.summary().contains("Estimated cost unknown"));
    tree.close();
}

#[test]
fn a_waiting_assignment_needs_the_same_owner_and_a_revision_that_still_accepts_work() {
    for inherited in [false, true] {
        let (tree, query, [goal, _]) = setup("goal-place-owner");
        occupied(&tree);
        let group = if inherited {
            start(&tree, &message(&goal, 1, "references")).unwrap();
            tree.request("book", 1, &TaskReport::Each)
        } else {
            unscoped(&tree);
            for_goal(&tree, &goal, 1)
        };
        let (_, tasks) = tree
            .store
            .begin_group(&group, &folder(), &[waiting()], one_place())
            .unwrap();
        let id = &tasks[0].id;
        let mut pending = tree.store.due_task(id).unwrap().unwrap();
        assert!(tree.store.waiting_goal_current(&pending).unwrap());
        pending.parent = "top".into();
        assert!(!tree.store.waiting_goal_current(&pending).unwrap());
        pending.parent = "book".into();
        pending.project = Some("other".into());
        assert!(!tree.store.waiting_goal_current(&pending).unwrap());
        pending.project = Some(query.project.clone());
        let edit = request(
            &query,
            3,
            GoalChange::Edit {
                goal: goal.clone(),
                expected_revision: 1,
                text: "Check references".into(),
                done_when: None,
                stop_when: Some("The manuscript changes".into()),
            },
        );
        tree.store.change_goal(&edit, false, GoalActor::Drawer, 16).unwrap();
        assert!(tree.store.waiting_goal_current(&pending).unwrap());
        let change = correct(&query, &goal, 2);
        tree.store.change_goal(&change, false, GoalActor::Terminal, 17).unwrap();
        assert!(!tree.store.waiting_goal_current(&pending).unwrap());
        tree.end("index", &TurnState::Done);
        assert!(
            tree.store
                .begin_waiting(id, &ordinary("stale", "full-access"), 18, 1)
                .unwrap()
                .is_none()
        );
        assert!(tree.store.thread_meta("stale").unwrap().is_none());
        tree.close();
    }
}

#[test]
fn a_scoped_stop_between_taking_a_place_and_sending_the_prompt_closes_only_that_dispatch() {
    let (tree, query, [first, second]) = setup("goal-place-dispatch");
    unscoped(&tree);
    assign(&tree, &for_goal(&tree, &first, 1), "references").unwrap();
    assign(&tree, &for_goal(&tree, &second, 1), "endings").unwrap();
    tree.store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 16)
        .unwrap();
    let source = Observation::take(std::path::Path::new("/"), None, 17);
    let refused = tree.store.record_delegate_source("references", 1, &source).unwrap_err();
    assert!(refused.contains("closed goal revision"), "{refused}");
    tree.store.record_delegate_source("endings", 1, &source).unwrap();
    tree.close();
}

#[test]
fn an_attached_parent_waiting_for_its_delegates_yields_its_place_without_losing_the_goal() {
    let (tree, query, [goal, _]) = setup("goal-place-yield");
    unscoped(&tree);
    let owner = assign(&tree, &for_goal(&tree, &goal, 1), "reader").unwrap();
    let nested = tree.give("reader", &["citation"]).remove(0);
    tree.end("reader", &TurnState::Done);
    let queue = tree
        .store
        .project_queue(&query.project, Some(&DelegationSettings::default()), &[])
        .unwrap();
    assert_eq!((queue.running, queue.waiting), (1, 1));
    let tasks: Vec<_> = queue.for_goal(Some(&goal)).collect();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].task, owner);
    assert!(tasks[0].waiting_for.is_some());
    assert_eq!(tasks[0].position, None);
    assert_eq!(tasks[1].task, nested);
    assert_eq!(tasks[1].waiting_for, None);
    tree.close();
}

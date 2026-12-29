use super::*;
use crate::harness::LIMITED_ACCESS;

const EDGES: [(&str, &str); 5] = [
    ("parent", "branch"),
    ("parent", "sibling"),
    ("branch", "child"),
    ("child", "leaf"),
    ("child", "independent"),
];

fn branch() -> Store {
    let store = store_in_temp("promotion");
    begin_thread(&store, "parent", "Parent");
    for (parent, child) in EDGES {
        begin_thread(&store, child, child);
        store
            .conn
            .execute(
                "UPDATE threads SET mode=?2,model='example',effort='high' WHERE id=?1",
                params![child, LIMITED_ACCESS.id()],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
             VALUES (?1,'folder',?2,1,?1,'hash','collecting',10)",
                params![child, parent],
            )
            .unwrap();
        store.conn.execute(
            "INSERT INTO tasks (id,at,seq,person_chose,group_id,position,instance,model,effort,cwd,access,limited_to,state,created_at,child_thread,child_turn)
             VALUES (?1,0,1,0,?1,0,'claude-code','example','high','/tmp',?2,'commands','working',10,?1,1)",
            params![child,LIMITED_ACCESS.id()],
        ).unwrap();
    }
    store
}

fn expect_branch(store: &Store, root: &str, expected: &[&str]) {
    let mut attached = store.attached_children(root, None).unwrap();
    attached.sort();
    assert_eq!(attached, expected);
}

fn expect_scope(store: &Store, child: &str, stop: Option<&str>, delivery: &str) {
    let saved = store
        .conn
        .query_row(
            "SELECT t.stop_scope,g.delivery FROM tasks t JOIN task_groups g ON g.id=t.group_id WHERE t.id=?1",
            [child],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap();
    assert_eq!(saved.0.as_deref(), stop, "{child}");
    assert_eq!(saved.1, delivery, "{child}");
}

#[test]
fn stop_follows_the_promoted_root_through_descendants_until_the_next_independent_thread() {
    let store = branch();
    let path = store.path().to_owned();
    expect_branch(&store, "parent", &["branch", "child", "independent", "leaf", "sibling"]);
    let origin = store.task_parent("branch").unwrap().unwrap();
    for id in ["independent", "branch"] {
        let (_, task) = store.promote(id, id).unwrap().pop().unwrap();
        assert!(task.independent);
        assert_eq!(task.state.as_str(), "working");
        assert!(store.promote(id, id).unwrap().is_empty());
    }
    expect_branch(&store, "parent", &["sibling"]);
    expect_branch(&store, "branch", &["child", "leaf"]);
    assert_eq!(store.attached_children("parent", Some(1)).unwrap(), ["sibling"]);
    assert!(store.attached_children("branch", Some(2)).unwrap().is_empty());
    assert_eq!(store.active_delegates("parent").unwrap().len(), 1);
    store.stop_tasks(Some("parent"), Some(1), Some(1)).unwrap();
    expect_scope(&store, "sibling", Some("thread"), "suppressed");
    expect_scope(&store, "branch", None, "suppressed");
    assert!(store.task_progress("parent", "/tmp").unwrap().is_empty());
    for id in ["child", "leaf", "independent"] {
        expect_scope(&store, id, None, "collecting");
    }
    store.stop_tasks(Some("branch"), None, None).unwrap();
    for id in ["branch", "child", "leaf"] {
        expect_scope(&store, id, Some("thread"), "suppressed");
    }
    expect_scope(&store, "independent", None, "suppressed");
    assert!(store.promote("leaf", "leaf").unwrap().is_empty());
    store.close().unwrap();
    let store = Store::open(&path, 30).unwrap();
    expect_branch(&store, "parent", &["sibling"]);
    expect_branch(&store, "branch", &["child", "leaf"]);
    let mut source = store.task_parent("branch").unwrap().unwrap();
    assert!(source.independent);
    source.independent = false;
    assert_eq!(source, origin);
    for id in ["branch", "child", "leaf", "sibling"] {
        assert_eq!(store.task_for_child(id).unwrap().unwrap().1.state.as_str(), "stopped");
    }
    assert_eq!(
        store.task_for_child("independent").unwrap().unwrap().1.state.as_str(),
        "interrupted"
    );
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn archive_holds_only_attached_waits_and_global_stop_reaches_every_root() {
    let store = branch();
    store.promote("branch", "branch").unwrap().pop().unwrap();
    let held = |id| {
        store
            .conn
            .query_row("SELECT waits_stopped FROM threads WHERE id=?1", [id], |r| {
                r.get::<_, bool>(0)
            })
            .unwrap()
    };
    store.archive_thread("parent", true).unwrap();
    assert!(held("sibling"));
    assert!(!held("branch") && !held("child") && !held("leaf"));
    store.promote("independent", "independent").unwrap().pop().unwrap();
    store.archive_thread("branch", true).unwrap();
    assert!(held("child") && held("leaf"));
    assert!(!held("independent"));
    store.stop_tasks(None, None, None).unwrap();
    expect_scope(&store, "independent", Some("thread"), "suppressed");
}

#[test]
fn archive_recovery_drops_queued_follow_ups_only_inside_the_attached_branch() {
    use crowbar_protocol::lever::QueuedState;
    let store = branch();
    let path = store.path().to_owned();
    store.promote("independent", "independent").unwrap().pop().unwrap();
    for (thread_id, state) in [
        ("leaf", QueuedState::Queued),
        ("child", QueuedState::Steering),
        ("independent", QueuedState::Queued),
        ("sibling", QueuedState::Queued),
    ] {
        store.finish_turn(thread_id, 1, &TurnState::Done, None, 18).unwrap();
        store.finish_task(thread_id, 1, 19).unwrap().finished().unwrap();
        store
            .insert_queued(NewQueuedTurn {
                return_from: None,
                conversation: None,
                thread_id,
                catalog_folder: None,
                turn_number: 1,
                text: "Follow up",
                has_quotes: false,
                from_surface: true,
                from_person: true,
                requires_caller: false,
                sent_by: None,
                had_shares: false,
                images: None,
                documents: None,
                delegate: None,
                mode: None,
                state,
                now: 20,
            })
            .unwrap();
    }
    store.archive_thread("branch", true).unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 30).unwrap();
    for (thread, expected) in [
        ("leaf", QueuedState::Dropped),
        ("child", QueuedState::Dropped),
        ("independent", QueuedState::Queued),
        ("sibling", QueuedState::Queued),
    ] {
        assert_eq!(store.queued_of(thread, true).unwrap()[0].1.state, expected, "{thread}");
    }
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn only_groups_with_an_active_attached_member_take_space_in_a_parent_handoff() {
    let store = branch();
    store
        .conn
        .execute_batch(
            "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
         SELECT 'refused','high',0,1,0,group_id,1,instance,model,cwd,access,limited_to,'refused',10,10 FROM tasks WHERE id='branch';",
        )
        .unwrap();
    assert_eq!(store.task_progress("parent", "/tmp").unwrap().len(), 3);
    store.promote("branch", "branch").unwrap().pop().unwrap();
    let tasks = store.task_progress("parent", "/tmp").unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].result.task.id, "sibling");
    store.promote("sibling", "sibling").unwrap().pop().unwrap();
    assert!(store.task_progress("parent", "/tmp").unwrap().is_empty());
    assert!(store.task_handoff_pending("parent").unwrap());
}

#[test]
fn promotion_rechecks_the_target_and_never_claims_a_ready_return() {
    let store = branch();
    for update in [
        "mode='unrestricted'",
        "harness_instance='other'",
        "model='other'",
        "cwd='/'",
        "effort='low'",
        "archived=1",
    ] {
        store
            .conn
            .execute(&format!("UPDATE threads SET {update} WHERE id='branch'"), [])
            .unwrap();
        assert!(store.promote("branch", "branch").unwrap().is_empty(), "{update}");
        store.conn.execute("UPDATE threads SET mode=?1,harness_instance='claude-code',model='example',cwd='/tmp',effort='high',archived=0 WHERE id='branch'",[LIMITED_ACCESS.id()]).unwrap();
    }
    store.finish_turn("branch", 1, &TurnState::Done, None, 19).unwrap();
    let result = store.finish_task("branch", 1, 20).unwrap().finished().unwrap();
    let mut task = result.assignment.1;
    assert!(result.ready.is_some());
    expect_scope(&store, "branch", None, "ready");
    task.return_pending = true;
    assert_eq!(store.task_for_child("branch").unwrap().unwrap().1, task);
    assert!(store.promote("branch", "sibling").unwrap().is_empty());
    let (_, promoted) = store.promote("branch", "branch").unwrap().pop().unwrap();
    assert!(promoted.supersedes(&task));
    assert!(!task.supersedes(&promoted));
    task.independent = true;
    assert_eq!(task, promoted);
    assert!(store.finish_task("branch", 1, 21).unwrap().finished().is_none());
    expect_scope(&store, "branch", None, "ready");
    store.stop_tasks(Some("parent"), None, None).unwrap();
    expect_scope(&store, "branch", None, "suppressed");
    task.return_pending = false;
    assert_eq!(store.task_for_child("branch").unwrap().unwrap().1, task);
}

#[test]
fn every_set_of_independent_threads_keeps_its_assignments_and_defines_the_boundary_of_stop() {
    for mask in 0..1 << EDGES.len() {
        let store = branch();
        let path = store.path().to_owned();
        let mut attached = vec!["parent"];
        let mut assignments = Vec::new();
        for (bit, (parent, child)) in EDGES.into_iter().enumerate() {
            let mut original = store.task_parent(child).unwrap().unwrap();
            if mask & (1 << bit) != 0 {
                original.independent = true;
                assert_eq!(
                    store.promote(child, child).unwrap().len(),
                    1,
                    "mask {mask:05b}, {child}"
                );
            } else if attached.contains(&parent) {
                attached.push(child);
            }
            assignments.push((child, original));
        }
        store.stop_tasks(Some("parent"), None, None).unwrap();
        store.close().unwrap();
        let store = Store::open(&path, 30).unwrap();
        for (child, original) in assignments {
            let state = store.task_for_child(child).unwrap().unwrap().1.state;
            let expected = if attached.contains(&child) {
                "stopped"
            } else {
                "interrupted"
            };
            assert_eq!(state.as_str(), expected, "mask {mask:05b}, {child}");
            assert_eq!(
                store.task_parent(child).unwrap(),
                Some(original),
                "mask {mask:05b}, {child}"
            );
        }
        store.close().unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

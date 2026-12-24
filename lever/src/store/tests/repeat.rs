use super::*;

#[test]
fn deletion_keeps_the_dispatch_decision_for_each_ending_and_never_the_childs_progress() {
    for admission in [None, Some("initial"), Some("resume"), Some("send-again")] {
        for evidence in ["none", "source", "answer"] {
            let store = three_assignments_with_queued_questions();
            let path = store.path().to_owned();
            store.conn.execute_batch(
                "UPDATE turns SET state='interrupted',ended_at=11,origin='assignment',mode='read-only',answer='Earlier reply'
                 WHERE thread_id<>'parent';
                 UPDATE task_groups SET delivery='held';
                 INSERT INTO turns(thread_id,turn_number,message,state,mode,origin,created_at,ended_at)
                 VALUES ('one',2,'Read','interrupted','read-only','assignment',12,13),
                        ('two',2,'Read','failed','read-only','assignment',12,13),
                        ('three',2,'Read','stopped','read-only','assignment',12,13);"
            ).unwrap();
            store
                .conn
                .execute(
                    "UPDATE turns SET review_admission=?1,review_source=CASE WHEN ?2='source' THEN '{}' END,
                    answer=CASE WHEN ?2='answer' THEN 'New reply' ELSE '' END WHERE turn_number=2",
                    params![admission, evidence],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "UPDATE tasks SET child_turn=2,progress_turn=CASE WHEN ?1='send-again' THEN 1 END,
                 state=CASE position WHEN 0 THEN 'interrupted' WHEN 1 THEN 'failed' ELSE 'stopped' END,ended_at=13",
                    [admission],
                )
                .unwrap();
            let repeat = admission == Some("send-again") && evidence == "none";
            let unsent = matches!(admission, Some("initial" | "resume")) && evidence == "none";
            let expected = [Some(!unsent), repeat.then_some(true), repeat.then_some(true)];
            let before = store.group_tasks("parent", "group").unwrap();
            for (index, child) in ["one", "two", "three"].iter().enumerate() {
                assert_eq!(
                    before[index].prompt_may_have_been_sent, expected[index],
                    "{admission:?} {evidence} {child}"
                );
                assert_eq!(before[index].progress_turn, repeat.then_some(1));
                store.take_recovery_changes().unwrap();
                store.delete_thread(child, 14).unwrap();
            }
            store.close().unwrap();
            let store = Store::open(&path, 15).unwrap();
            let after = store.group_tasks("parent", "group").unwrap();
            for (index, task) in after.iter().enumerate() {
                assert_eq!(task.state, before[index].state);
                assert_eq!(
                    task.prompt_may_have_been_sent, expected[index],
                    "{admission:?} {evidence} {index}"
                );
                assert!(task.child.is_none() && task.activity.is_none() && task.progress_turn.is_none());
                assert!(crowbar_protocol::lever::RecoveryAction::for_task(task).is_none());
            }
            assert_eq!(after.len(), 3);
            assert!(
                !store
                    .conn
                    .prepare("SELECT 1 FROM tasks WHERE progress_turn IS NOT NULL")
                    .unwrap()
                    .exists([])
                    .unwrap()
            );
            store.close().unwrap();
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }
}

#[test]
fn deleting_two_held_children_before_a_refresh_publishes_the_latest_group_once() {
    let store = three_assignments_with_queued_questions();
    store.conn.execute_batch(
        "UPDATE turns SET state='interrupted',ended_at=11,origin='assignment',mode='read-only',review_admission='initial';
         UPDATE tasks SET state='interrupted',ended_at=11;
         UPDATE task_groups SET delivery='held';"
    ).unwrap();
    store.take_recovery_changes().unwrap();
    for child in ["one", "two"] {
        store.delete_thread(child, 14).unwrap();
    }
    let changed = store.take_recovery_changes().unwrap();
    assert_eq!(changed.len(), 3);
    assert!(changed[..2].iter().all(|(_, task)| task.child.is_none()));
    assert!(changed[2].1.child.is_some());
    assert!(store.take_recovery_changes().unwrap().is_empty());
}

#[test]
fn a_saved_stop_before_the_repeat_ended_keeps_earlier_progress_after_restart() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store
        .conn
        .execute_batch(
            "UPDATE turns SET state='interrupted',ended_at=11,origin='assignment',mode='read-only',answer='Earlier reply'
         WHERE thread_id='one';
         INSERT INTO turns(thread_id,turn_number,message,state,mode,origin,created_at,review_admission)
         VALUES ('one',2,'Read','working','read-only','assignment',12,'send-again');
         UPDATE tasks SET child_turn=2,progress_turn=1,stop_scope='task' WHERE id='first';",
        )
        .unwrap();
    store.close().unwrap();
    for now in [15, 18] {
        let store = Store::open(&path, now).unwrap();
        let tasks = store.group_tasks("parent", "group").unwrap();
        assert_eq!(tasks[0].state.as_str(), "stopped");
        assert_eq!(tasks[0].prompt_may_have_been_sent, Some(true));
        assert_eq!(tasks[0].activity.as_deref(), Some("Earlier reply"));
        assert_eq!(tasks[0].progress_turn, Some(1));
        assert!(crowbar_protocol::lever::RecoveryAction::for_task(&tasks[0]).is_none());
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn schema_48_does_not_infer_a_repeat_from_an_orphaned_progress_turn() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store.close().unwrap();
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(super::limits::BEFORE_LIMITS).unwrap();
    old.execute_batch(
        "ALTER TABLE tasks DROP COLUMN deleted_prompt_may_have_been_sent;
         UPDATE meta SET value='48' WHERE key='schema_version';
         UPDATE tasks SET child_thread=NULL,child_turn=NULL,progress_turn=1,ended_at=13,
             state=CASE position WHEN 0 THEN 'interrupted' WHEN 1 THEN 'failed' ELSE 'stopped' END;
         DELETE FROM threads WHERE id<>'parent';",
    )
    .unwrap();
    drop(old);
    for now in [14, 16] {
        let store = Store::open(&path, now).unwrap();
        let tasks = store.group_tasks("parent", "group").unwrap();
        assert_eq!(tasks.len(), 3);
        for (task, expected) in tasks.iter().zip([Some(true), None, None]) {
            assert_eq!(task.prompt_may_have_been_sent, expected);
            assert!(task.child.is_none() && task.activity.is_none() && task.progress_turn.is_none());
            assert!(crowbar_protocol::lever::RecoveryAction::for_task(task).is_none());
        }
        assert!(
            !store
                .conn
                .prepare("SELECT 1 FROM tasks WHERE progress_turn IS NOT NULL")
                .unwrap()
                .exists([])
                .unwrap()
        );
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_failed_delete_keeps_the_original_progress_and_child_link_together() {
    let store = three_assignments_with_queued_questions();
    store
        .conn
        .execute_batch(
            "UPDATE turns SET state='interrupted',ended_at=11,origin='assignment',mode='read-only',answer='Earlier reply'
         WHERE thread_id='one';
         INSERT INTO turns(thread_id,turn_number,message,state,mode,origin,created_at,ended_at,review_admission)
         VALUES ('one',2,'Read','failed','read-only','assignment',12,13,'send-again');
         UPDATE tasks SET child_turn=2,progress_turn=1,state='failed',ended_at=13 WHERE id='first';
         CREATE TRIGGER deny_delete BEFORE DELETE ON threads BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let before = store.group_tasks("parent", "group").unwrap();
    assert_eq!(before[0].progress_turn, Some(1));
    assert!(store.delete_thread("one", 14).is_err());
    assert_eq!(store.group_tasks("parent", "group").unwrap(), before);
    assert!(
        !store
            .conn
            .prepare("SELECT 1 FROM tasks WHERE deleted_prompt_may_have_been_sent IS NOT NULL")
            .unwrap()
            .exists([])
            .unwrap()
    );
    store.conn.execute_batch("DROP TRIGGER deny_delete;").unwrap();
    let deleted = store.delete_thread("one", 15).unwrap();
    assert_eq!(deleted.len(), 1);
    let task = &deleted[0].1;
    assert_eq!(task.prompt_may_have_been_sent, Some(true));
    assert!(task.child.is_none() && task.progress_turn.is_none() && task.activity.is_none());
}

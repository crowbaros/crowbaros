use super::desktop::{launch, task};
use super::*;
use crate::store::NextStart;
use crowbar_protocol::lever::{RetryState, StartFailure, TaskState};

fn assigned(name: &str) -> Store {
    let store = store_in_temp(name);
    begin_thread(&store, "parent", "Check");
    launch(&store, &task().into(), "child");
    store
}

fn failed(store: &Store) -> NextStart {
    store.start_failed("child", 1, None, &StartFailure::Exited).unwrap()
}

fn summary(store: &Store) -> crowbar_protocol::lever::TaskSummary {
    store.child_assignment("child", Some(1)).unwrap().unwrap().1
}

#[test]
fn an_assignment_starts_no_more_than_its_limit_and_keeps_what_happened() {
    let store = assigned("retry-limit");
    assert_eq!(summary(&store).retry, None);
    assert!(!store.start_again("child", 1).unwrap());
    for next in 2..=NextStart::LIMIT {
        assert_eq!(failed(&store), NextStart::Waits(next));
        let waiting = summary(&store);
        assert!(waiting.waits_to_retry());
        assert_eq!(waiting.retry.unwrap().attempt, next);
        assert_eq!(failed(&store), NextStart::No, "one failed start is counted once");
        assert!(store.start_again("child", 1).unwrap());
        assert!(!store.start_again("child", 1).unwrap());
        let started = summary(&store).retry.unwrap();
        assert_eq!((started.attempt, started.state), (next, RetryState::Started));
    }
    assert_eq!(failed(&store), NextStart::Spent);
    assert!(!store.start_again("child", 1).unwrap());
    store
        .finish_turn(
            "child",
            1,
            &TurnState::Failed,
            Some("The harness exited unexpectedly."),
            20,
        )
        .unwrap();
    store.finish_task("child", 1, 21).unwrap();
    let ended = summary(&store);
    assert_eq!(ended.state, TaskState::Failed);
    assert_eq!(
        ended.retry_status().as_deref(),
        Some("Tried 3 times. No prompt was sent.")
    );
}

#[test]
fn a_start_that_worked_stays_in_the_tasks_history() {
    let store = assigned("retry-worked");
    assert_eq!(failed(&store), NextStart::Waits(2));
    assert!(store.start_again("child", 1).unwrap());
    store
        .conn
        .execute("UPDATE turns SET review_source='{}' WHERE thread_id='child'", [])
        .unwrap();
    store.finish_turn("child", 1, &TurnState::Done, None, 20).unwrap();
    store.finish_task("child", 1, 21).unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    let task = summary(&Store::open(&path, 30).unwrap());
    assert_eq!(task.retry_status().as_deref(), Some("Finished on attempt 2"));
    assert_eq!(task.retry.unwrap().reason, StartFailure::Exited);
}

#[test]
fn nothing_that_may_have_been_sent_or_was_closed_starts_again() {
    let closed = [
        ("sent", "UPDATE turns SET review_source='{}' WHERE thread_id='child'"),
        ("answered", "UPDATE turns SET answer='Reply' WHERE thread_id='child'"),
        (
            "acted",
            "INSERT INTO acts(id,thread_id,turn_number,harness_call_id,kind,title,state,seq) VALUES ('a','child',1,'c','execute','Run','done',1)",
        ),
        (
            "asked",
            "INSERT INTO requests(id,thread_id,turn_number,kind,title,answers,state,seq) VALUES ('r','child',1,'command','Run','[]','waiting',1)",
        ),
        (
            "resumed",
            "UPDATE turns SET review_admission='resume' WHERE thread_id='child'",
        ),
        (
            "repeated",
            "UPDATE turns SET review_admission='send-again' WHERE thread_id='child'",
        ),
        (
            "unknown",
            "UPDATE turns SET review_admission=NULL WHERE thread_id='child'",
        ),
        ("ended", "UPDATE turns SET state='failed' WHERE thread_id='child'"),
        ("cancelled", "UPDATE tasks SET stop_scope='task'"),
        (
            "group stopped",
            "UPDATE task_groups SET delivery='suppressed',stopped=1",
        ),
        ("child stopped", "UPDATE threads SET waits_stopped=1 WHERE id='child'"),
        ("parent stopped", "UPDATE threads SET waits_stopped=1 WHERE id='parent'"),
        ("child archived", "UPDATE threads SET archived=1 WHERE id='child'"),
        ("parent archived", "UPDATE threads SET archived=1 WHERE id='parent'"),
        ("settled", "UPDATE tasks SET state='failed',ended_at=20"),
    ];
    for (name, change) in closed {
        let store = assigned("retry-closed");
        store
            .conn
            .execute_batch(change)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(failed(&store), NextStart::No, "{name}");
        assert_eq!(summary(&store).retry, None, "{name}");
    }
    let store = assigned("retry-session");
    let other = store.start_failed("child", 1, Some("replaced"), &StartFailure::Exited);
    assert_eq!(other.unwrap(), NextStart::No);
    assert_eq!(
        store.start_failed("parent", 1, None, &StartFailure::Exited).unwrap(),
        NextStart::No
    );
}

#[test]
fn a_restart_holds_a_waiting_start_for_the_person() {
    let store = assigned("retry-restart");
    assert_eq!(failed(&store), NextStart::Waits(2));
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 30).unwrap();
    let task = summary(&store);
    assert_eq!(task.state, TaskState::Interrupted);
    assert_eq!(
        task.recovery.unwrap().state,
        crowbar_protocol::lever::RecoveryState::Unsent
    );
    assert_eq!(task.retry_status().as_deref(), Some("Tried once. No prompt was sent."));
    assert!(!store.start_again("child", 1).unwrap());
}

#[test]
fn a_store_from_before_retries_keeps_its_tasks() {
    let store = assigned("retry-upgrade");
    let path = store.path().to_owned();
    store.close().unwrap();
    let old = Connection::open(&path).unwrap();
    old.execute_batch(super::limits::BEFORE_LIMITS).unwrap();
    old.execute_batch(
        "ALTER TABLE tasks DROP COLUMN starts; ALTER TABLE tasks DROP COLUMN start_failure;
         ALTER TABLE tasks DROP COLUMN last_start_failed; ALTER TABLE tasks DROP COLUMN person_chose;
         UPDATE meta SET value='64' WHERE key='schema_version';",
    )
    .unwrap();
    drop(old);
    let task = summary(&Store::open(&path, 30).unwrap());
    assert_eq!((task.state, task.retry), (TaskState::Interrupted, None));
}

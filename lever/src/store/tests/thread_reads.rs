use super::*;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use std::cell::Cell;

fn with_full_scan_steps<T>(store: &Store, work: impl FnOnce() -> T) -> (T, i32) {
    thread_local! {
        static STEPS: Cell<i32> = const { Cell::new(0) };
    }
    STEPS.set(0);
    store.conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event| {
            if let TraceEvent::Profile(stmt, _) = event {
                STEPS.set(STEPS.get() + stmt.get_status(rusqlite::StatementStatus::FullscanStep));
            }
        }),
    );
    let result = work();
    store.conn.trace_v2(TraceEventCodes::empty(), None);
    (result, STEPS.get())
}

fn read_thread(store: &Store) -> (TurnRecord, i32) {
    let (thread, steps) = with_full_scan_steps(store, || store.get_thread("target").unwrap().unwrap());
    let [turn] = thread.turns.try_into().unwrap();
    assert_eq!(
        turn.requests.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["r1", "r2"]
    );
    assert_eq!(
        turn.notes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        ["n1", "n2"]
    );
    assert_eq!(
        turn.steered.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert_eq!(
        turn.queued.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
        ["q2", "q1"]
    );
    (turn, steps)
}

#[test]
fn recovering_a_group_stop_skips_unrelated_queue_history() {
    let measure = |count| {
        let store = three_assignments_with_queued_questions();
        let path = store.path().to_owned();
        store
            .conn
            .execute(
                "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n < ?1)
                 INSERT INTO queued (id,thread_id,turn_number,text,state,created_at)
                 SELECT 'past-' || n,'parent',1,'Earlier','dropped',10 FROM numbers",
                [count],
            )
            .unwrap();
        let stop = store.group_to_stop("parent", "group", true).unwrap().unwrap();
        store.stop_group(&stop, 12).unwrap();
        let ((), steps) = with_full_scan_steps(&store, || schema::recover_tasks(&store.conn, 13).unwrap());
        assert_eq!(store.queued_of("one", true).unwrap()[0].1.state.as_str(), "dropped");
        store.close().unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        steps
    };
    assert_eq!(measure(1), measure(1_000));
}

#[test]
fn reading_turns_skips_other_threads_on_new_and_reopened_stores() {
    let store = store_in_temp("read-turns");
    begin_thread(&store, "target", "Review");
    store
        .conn
        .execute_batch(
            "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq) VALUES
                 ('r2','target',1,'question','Second','[]','waiting',2),
                 ('r1','target',1,'question','First','[]','answered',1);
             INSERT INTO notes (id,thread_id,turn_number,raw_json,plain_text,seq) VALUES
                 ('n2','target',1,'{}','Second',2), ('n1','target',1,'{}','First',1);
             INSERT INTO steers (thread_id,seq,turn_number,text,at,created_at) VALUES
                 ('target',1,1,'first',0,10), ('target',1,1,'second',0,11);
             INSERT INTO queued (id,thread_id,turn_number,text,state,created_at) VALUES
                 ('q2','target',1,'First','dropped',10), ('q1','target',1,'Second','queued',11);",
        )
        .unwrap();
    let (turn, steps) = read_thread(&store);
    assert_eq!(turn.requests[1].state, RequestState::Waiting);
    begin_thread(&store, "other", "Unrelated");
    store
        .conn
        .execute_batch(
            "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq)
                 VALUES ('r3','other',1,'question','Other','[]','answered',1);
             INSERT INTO notes (id,thread_id,turn_number,raw_json,plain_text,seq) VALUES ('n3','other',1,'{}','Other',1);
             INSERT INTO steers (thread_id,seq,turn_number,text,at,created_at) VALUES ('other',1,1,'other',0,12);
             INSERT INTO queued (id,thread_id,turn_number,text,state,created_at) VALUES ('q3','other',1,'Other','dropped',12);",
        )
        .unwrap();
    assert_eq!(read_thread(&store).1, steps);
    assert_eq!(steps, 0);

    let path = store.path().to_owned();
    store.close().unwrap();
    let reopened = Store::open(&path, 13).unwrap();
    let (recovered, after) = read_thread(&reopened);
    assert_eq!(after, steps);
    assert_eq!(recovered.state, TurnState::Interrupted);
    assert_eq!(recovered.requests[1].state, RequestState::Withdrawn);
    assert_eq!(recovered.queued, turn.queued);
    reopened
        .conn
        .execute_batch(
            "DROP INDEX requests_by_turn;
             DROP INDEX notes_by_turn;
             DROP INDEX steers_by_turn;
             DROP INDEX queued_by_turn;",
        )
        .unwrap();
    assert!(read_thread(&reopened).1 > steps);
}

#[test]
fn one_changed_summary_skips_unrelated_threads_and_finished_tasks() {
    thread_local! {
        static SCANS: Cell<i32> = const { Cell::new(0) };
    }
    let store = store_in_temp("list-changes");
    store
        .conn
        .execute_batch(
            "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n<500)
         INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at)
         SELECT 'book-' || n,'opencode','OpenCode','ask-first','Book','/tmp',1,2 FROM numbers;
         INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT id,1,'Question','Answer','done',1,2 FROM threads;
         INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
         SELECT 'g-' || id,'folder',id,1,'caller','hash',1 FROM threads;
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
         SELECT 't-' || id,'high',0,1,0,'g-' || id,0,'one','model','/tmp','read-only','commands','refused',1,2 FROM threads;
         UPDATE threads SET updated_at=5 WHERE id='book-27';
         UPDATE threads SET updated_at=6 WHERE id='book-27';",
        )
        .unwrap();
    let ids = store.take_list_changes().unwrap();
    assert_eq!(ids, ["book-27".to_string()].into());
    assert!(store.take_list_changes().unwrap().is_empty());
    SCANS.set(0);
    store.conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event| {
            if let TraceEvent::Profile(stmt, _) = event {
                SCANS.set(SCANS.get() + stmt.get_status(rusqlite::StatementStatus::FullscanStep));
            }
        }),
    );
    let rows = store.changed_threads(&ids).unwrap();
    assert!(store.groups_collecting(None).unwrap().is_empty());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "book-27");
    assert_eq!(SCANS.get(), 0);
    store.list_threads().unwrap();
    assert!(SCANS.get() >= 499);
}

#[test]
fn retrying_an_ending_in_the_same_second_tracks_the_unread_change() {
    let store = store_in_temp("retry-unread");
    let turn = begin_thread(&store, "target", "Review");
    store.take_list_changes().unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER refuse_unread BEFORE UPDATE OF unread ON threads
         BEGIN SELECT RAISE(ABORT, 'busy'); END;",
        )
        .unwrap();
    let finish = || store.finish_turn("target", turn, &TurnState::Done, None, 10);
    assert!(finish().is_err());
    assert!(store.take_list_changes().unwrap().is_empty());
    store.conn.execute_batch("DROP TRIGGER refuse_unread").unwrap();
    finish().unwrap();
    let changed = store.take_list_changes().unwrap();
    assert_eq!(changed, ["target".to_string()].into());
    let rows = store.changed_threads(&changed).unwrap();
    assert!(rows[0].unread);
    assert_eq!(rows[0].updated, 10);
}

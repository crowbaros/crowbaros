use super::*;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use std::cell::Cell;

fn read_thread(store: &Store) -> (TurnRecord, i32) {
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
    let thread = store.get_thread("target").unwrap().unwrap();
    store.conn.trace_v2(TraceEventCodes::empty(), None);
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
    (turn, STEPS.get())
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
             INSERT INTO steers (thread_id,turn_number,text,at,created_at) VALUES
                 ('target',1,'first',0,10), ('target',1,'second',0,11);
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
             INSERT INTO steers (thread_id,turn_number,text,at,created_at) VALUES ('other',1,'other',0,12);
             INSERT INTO queued (id,thread_id,turn_number,text,state,created_at) VALUES ('q3','other',1,'Other','dropped',12);",
        )
        .unwrap();
    assert_eq!(read_thread(&store).1, steps);
    assert_eq!(steps, 0);

    let path = store.path().to_owned();
    store
        .conn
        .execute_batch(
            "DROP INDEX requests_by_turn;
             DROP INDEX notes_by_turn;
             DROP INDEX steers_by_turn;
             DROP INDEX queued_by_turn;",
        )
        .unwrap();
    assert!(read_thread(&store).1 > steps);
    store.close().unwrap();
    let reopened = Store::open(&path, 13).unwrap();
    let (recovered, after) = read_thread(&reopened);
    assert_eq!(after, steps);
    assert_eq!(recovered.state, TurnState::Interrupted);
    assert_eq!(recovered.requests[1].state, RequestState::Withdrawn);
    assert_eq!(recovered.queued, turn.queued);
}

use super::order::{end, folder, plans, request};
use super::*;
use crate::store::DelegatePlan;
use crowbar_protocol::lever::{DelegateAccess, TaskReport};
use proptest::prelude::*;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use std::cell::Cell;
use std::ops::Range;

pub(super) fn steps<T>(store: &Store, run: impl FnOnce() -> T) -> (i64, T) {
    thread_local! {
        static STEPS: Cell<i64> = const { Cell::new(0) };
    }
    store.conn.flush_prepared_statement_cache();
    store.conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event| {
            if let TraceEvent::Profile(statement, _) = event {
                let steps = statement.get_status(rusqlite::StatementStatus::VmStep);
                STEPS.set(STEPS.get() + i64::from(steps));
            }
        }),
    );
    STEPS.set(0);
    let result = run();
    store.conn.trace_v2(TraceEventCodes::empty(), None);
    (STEPS.get(), result)
}

pub(super) fn bounded(what: &str, short: i64, long: i64) {
    assert!(
        short > 0 && long <= short * 2,
        "{what}: {short} steps in the short history, {long} in the long one"
    );
}

fn patch<'a>(thread: &'a str, turn: u64, call: &'a str, is_new: bool) -> ActPatch<'a> {
    ActPatch {
        thread_id: thread,
        turn_number: turn,
        harness_call_id: call,
        is_new,
        kind: Some("execute"),
        title: Some("Run a check"),
        state: Some(&ActState::Working),
        detail: Some("Running"),
        replace_detail: false,
    }
}

const TURNS: Range<i64> = 1..101;

fn long_thread(acts: i64) -> Store {
    let store = store_in_temp("lookups");
    begin_thread(&store, "book", "Book");
    store
        .conn
        .execute_batch(&format!(
            "WITH RECURSIVE n(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM n WHERE n<{turns})
             INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at)
             SELECT 'book',n,'Next','done',1,2 FROM n;
             UPDATE turns SET state='working',ended_at=NULL WHERE turn_number={turns};
             WITH RECURSIVE n(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM n WHERE n<{acts})
             INSERT INTO acts (id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
             SELECT 'act-'||n,'book',1+n*({turns}-2)/{acts},'call-'||n,'read','Read','done',n*10 FROM n;
             INSERT INTO acts (id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
             SELECT 'last-'||n,'book',{turns},'last-'||n,'read','Read','done',{acts}*10+n FROM
             (SELECT value AS n FROM json_each('[1,2,3]'));
             INSERT INTO thoughts (id,thread_id,turn_number,seq,at)
             SELECT 'thought-'||seq,'book',turn_number,seq+1,0 FROM acts WHERE id LIKE 'act-%';
             INSERT INTO compactions (id,thread_id,turn_number,state,started_at,seq,at)
             SELECT 'compaction-'||seq,'book',turn_number,'done',1,seq+2,0 FROM acts WHERE id LIKE 'act-%';
             INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
             SELECT 'subagent-'||seq,'claude-code','book',turn_number,'s-'||seq,'Check','done',1,seq+3 FROM acts WHERE id LIKE 'act-%';
             INSERT INTO steers (thread_id,turn_number,text,at,seq,created_at)
             SELECT 'book',turn_number,'Also',0,seq+4,1 FROM acts WHERE id LIKE 'act-%';
             INSERT INTO notes (id,thread_id,turn_number,raw_json,plain_text,seq,activity_seq)
             SELECT 'note-'||seq,'book',turn_number,'{{}}','Note',seq,seq+5 FROM acts WHERE id LIKE 'act-%';
             INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
             SELECT 'group-'||seq,'folder','book',turn_number,'key-'||seq,'hash',1 FROM acts WHERE id LIKE 'act-%' ORDER BY seq;
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
             SELECT 'task-'||a.seq||'-'||value,'high',0,a.seq+6+value,0,'group-'||a.seq,value,'one','m','/tmp','read-only','commands','refused',1,2
             FROM acts a, json_each('[0,1]') WHERE a.id LIKE 'act-%';",
            turns = TURNS.end - 1
        ))
        .unwrap();
    store
}

#[test]
fn recording_activity_takes_the_same_steps_in_a_long_thread() {
    let measured = |acts: i64| {
        let store = long_thread(acts);
        let turn = (TURNS.end - 1) as u64;
        let (next, seq) = steps(&store, || store.next_activity_seq("book").unwrap());
        assert_eq!(seq, acts * 10 + 8);
        let record = |call: &str, is_new| {
            let (steps, (turn, act)) = steps(&store, || {
                store.upsert_act(&patch("book", turn, call, is_new), 3).unwrap()
            });
            (steps, turn, act)
        };
        let (new, at, act) = record("fresh", true);
        assert_eq!((at, act.seq), (turn, Some(seq as u64)));
        let (oldest, at, act) = record("call-1", false);
        assert_eq!((at, act.id.as_str()), (1, "act-1"));
        let (missing, at, act) = record("unheard", false);
        assert_eq!((at, act.seq), (turn, Some(seq as u64 + 1)));
        let (place, _) = steps(&store, || store.act_of_call("book", None, "call-1").unwrap().unwrap());
        discard(store);
        [next, new, oldest, missing, place]
    };
    let (short, long) = (measured(500), measured(5000));
    for (index, what) in ["next place", "new act", "oldest act", "missing act", "place of a call"]
        .iter()
        .enumerate()
    {
        bounded(what, short[index], long[index]);
    }
}

#[test]
fn reading_the_newest_acts_of_one_turn_does_not_read_the_rest_of_the_thread() {
    let measured = |acts: i64| {
        let store = long_thread(acts);
        let (steps, found) = steps(&store, || store.done_acts("book", 100, None).unwrap());
        let found: Vec<_> = found.iter().map(|(call, _)| call.as_str()).collect();
        assert_eq!(found, ["last-3", "last-2", "last-1"]);
        discard(store);
        steps
    };
    bounded("one turn", measured(500), measured(5000));
}

#[test]
fn finding_the_thread_of_a_session_takes_the_same_steps_among_many_threads() {
    let measured = |threads: i64| {
        let store = store_in_temp("lookups-sessions");
        store
            .conn
            .execute(
                "WITH RECURSIVE n(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM n WHERE n<?1)
                 INSERT INTO threads (id,harness_instance,harness_name,harness_session_id,mode,title,cwd,created_at,updated_at)
                 SELECT 't-'||n,'one','One','s-'||n,'ask-first','Book','/tmp',1,2 FROM n",
                [threads],
            )
            .unwrap();
        let find = |session: &str| {
            steps(&store, || {
                store
                    .thread_by_harness_session_for_peers(&["one", "two"], "key", session)
                    .unwrap()
                    .map(|found| found.0)
            })
        };
        let (last, found) = find(&format!("s-{threads}"));
        assert_eq!(found, Some(format!("t-{threads}")));
        let (missing, found) = find("unheard");
        assert_eq!(found, None);
        discard(store);
        [last, missing]
    };
    let (short, long) = (measured(100), measured(2500));
    bounded("last session", short[0], long[0]);
    bounded("missing session", short[1], long[1]);
}

#[test]
fn looking_up_a_goal_alternative_does_not_read_unrelated_assignment_groups() {
    let measured = |acts| {
        let store = long_thread(acts);
        assert_eq!(
            store
                .conn
                .execute(
                    "UPDATE tasks SET copy=json_object('copy_id','draft','alternative',json_object())
                 WHERE id='task-10-0'",
                    [],
                )
                .unwrap(),
            1
        );
        let find = |copy| {
            let (count, origin) = steps(&store, || store.goal_alternative(copy).unwrap());
            assert!(origin.is_none());
            count
        };
        let counts = [find("draft"), find("missing")];
        discard(store);
        counts
    };
    let (short, long) = (measured(10), measured(500));
    bounded("alternative outside a goal", short[0], long[0]);
    bounded("missing copy", short[1], long[1]);
}

#[test]
fn a_database_made_without_the_lookups_keeps_its_name_and_history_and_gains_them() {
    let store = store_in_temp("lookups-gained");
    begin_thread(&store, "book", "Book");
    let (_, act) = store.upsert_act(&patch("book", 1, "call", true), 3).unwrap();
    let names = |conn: &Connection| -> Vec<String> {
        let mut names = conn
            .prepare("SELECT name FROM main.sqlite_master ORDER BY name")
            .unwrap();
        names
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let whole = names(&store.conn);
    let bare = Connection::open_in_memory().unwrap();
    bare.execute_batch(schema::SCHEMA).unwrap();
    let earlier = names(&bare);
    let lookups: Vec<_> = whole.iter().filter(|name| !earlier.contains(name)).collect();
    assert_eq!(
        lookups.len(),
        schema::LOOKUPS.matches("CREATE INDEX IF NOT EXISTS").count()
    );
    for name in &lookups {
        store.conn.execute_batch(&format!("DROP INDEX {name}")).unwrap();
        assert!(!schema::SCHEMA.contains(name.as_str()), "{name}");
    }
    assert_eq!(names(&store.conn), earlier);
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 4).unwrap();
    assert_eq!(names(&store.conn), whole);
    let kept = store.act_of_call("book", None, "call").unwrap().unwrap();
    assert_eq!(kept.id, act.id);
    discard(store);
}

#[test]
fn a_disk_too_full_for_the_lookups_leaves_the_database_open_without_them_until_a_later_start() {
    let store = long_thread(500);
    let names = |conn: &Connection| -> i64 {
        conn.query_row(
            "SELECT count(*) FROM main.sqlite_master WHERE type='index' AND instr(?1,'EXISTS '||name||' ON')",
            [schema::LOOKUPS],
            |r| r.get(0),
        )
        .unwrap()
    };
    let whole = names(&store.conn);
    assert!(store.has_lookups().unwrap() && whole > 0);
    for name in schema::LOOKUPS.split("EXISTS ").skip(1) {
        let name = name.split(' ').next().unwrap();
        store.conn.execute_batch(&format!("DROP INDEX {name}")).unwrap();
    }
    store.conn.execute_batch("VACUUM").unwrap();
    let path = store.path().to_owned();
    let state_identity = store.state_identity.clone();
    store.close().unwrap();

    let conn = connection::StoreConnection::new(Connection::open(&path).unwrap()).unwrap();
    let pages: i64 = conn.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
    conn.execute_batch(&format!("PRAGMA cache_size=5; PRAGMA max_page_count={}", pages + 12))
        .unwrap();
    schema::initialize(&conn, &path, 4).unwrap();
    assert_eq!(names(&conn), 0);
    let mut log = path.clone().into_os_string();
    log.push("-wal");
    assert!(std::fs::metadata(log).unwrap().len() < 5 * 4096);
    let full = Store {
        recovering_reminders: Vec::new(),
        path: path.clone(),
        state_identity,
        conn,
    };
    assert!(!full.has_lookups().unwrap());
    assert_eq!(full.next_activity_seq("book").unwrap(), 5008);
    let (_, act) = full.upsert_act(&patch("book", 100, "fresh", true), 5).unwrap();
    full.close().unwrap();

    let store = Store::open(&path, 6).unwrap();
    assert!(store.has_lookups().unwrap());
    assert_eq!(names(&store.conn), whole);
    assert_eq!(store.act_of_call("book", None, "fresh").unwrap().unwrap().id, act.id);
    discard(store);
}

#[test]
fn a_lookup_that_fails_for_another_reason_keeps_the_database_closed() {
    let store = store_in_temp("lookups-broken");
    store.conn.execute_batch("DROP TABLE steers").unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    let error = Store::open(&path, 4).err().unwrap();
    assert!(error.contains("no such table: main.steers"), "{error}");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[derive(Clone, Debug)]
enum Step {
    New(usize, u64, u8),
    Late(usize, u64, u8),
    Other(usize, u64, usize),
    Tasks(usize, u64, Vec<bool>),
    EmptyGroup(usize, u64),
    Undone(usize, u64, u8),
    Reopen,
}

const BOOKS: [&str; 2] = ["book", "other"];
const OTHERS: [&str; 5] = [
    "INSERT INTO thoughts (id,thread_id,turn_number,seq,at) VALUES (?1,?2,?3,?4,0)",
    "INSERT INTO compactions (id,thread_id,turn_number,state,started_at,seq,at) VALUES (?1,?2,?3,'done',1,?4,0)",
    "INSERT INTO subagents (id,harness_instance,harness_session_id,title,state,created_at,thread_id,turn_number,seq)
     VALUES (?1,'one',?1,'Check','done',1,?2,?3,?4)",
    "INSERT INTO steers (text,at,created_at,thread_id,turn_number,seq) VALUES (?1,0,1,?2,?3,?4)",
    "INSERT INTO notes (id,thread_id,turn_number,raw_json,plain_text,seq,activity_seq) VALUES (?1,?2,?3,'{}','',1,?4)",
];

fn histories() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        4 => (0..2usize, 1..5u64, 0..4u8).prop_map(|(b, t, c)| Step::New(b, t, c)),
        4 => (0..2usize, 1..5u64, 0..6u8).prop_map(|(b, t, c)| Step::Late(b, t, c)),
        5 => (0..2usize, 1..5u64, 0..OTHERS.len()).prop_map(|(b, t, o)| Step::Other(b, t, o)),
        3 => (0..2usize, 1..5u64, prop::collection::vec(any::<bool>(), 0..3)).prop_map(|(b, t, r)| Step::Tasks(b, t, r)),
        1 => (0..2usize, 1..5u64).prop_map(|(b, t)| Step::EmptyGroup(b, t)),
        1 => (0..2usize, 1..5u64, 0..6u8).prop_map(|(b, t, c)| Step::Undone(b, t, c)),
        1 => Just(Step::Reopen),
    ];
    prop::collection::vec(step, 1..60)
}

type Act = (String, String, i64, String, i64);

fn every_act(store: &Store) -> Vec<Act> {
    let mut all = store
        .conn
        .prepare("SELECT id,thread_id,turn_number,harness_call_id,seq FROM acts NOT INDEXED")
        .unwrap();
    all.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn scanned_seq(store: &Store, thread: &str) -> i64 {
    let mut newest = 0;
    for (table, column) in [
        ("acts", "seq"),
        ("thoughts", "seq"),
        ("compactions", "seq"),
        ("subagents", "seq"),
        ("steers", "seq"),
        ("notes", "activity_seq"),
        (
            "(SELECT t.seq,g.parent_thread AS thread_id FROM tasks t, task_groups g WHERE g.id=t.group_id)",
            "seq",
        ),
    ] {
        let mut rows = store
            .conn
            .prepare(&format!("SELECT thread_id,{column} FROM {table}"))
            .unwrap();
        let rows = rows
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))
            .unwrap();
        for row in rows {
            let (owner, seq) = row.unwrap();
            if owner == thread {
                newest = newest.max(seq.unwrap_or(0));
            }
        }
    }
    newest + 1
}

fn record_as_a_scan_would(store: &Store, thread: &str, turn: u64, call: &str, is_new: bool) {
    let before = every_act(store);
    let expected = before
        .iter()
        .filter(|act| act.1 == thread && act.3 == call && (!is_new || act.2 == turn as i64))
        .max_by_key(|act| act.4);
    let next = scanned_seq(store, thread);
    assert_eq!(store.next_activity_seq(thread).unwrap(), next);
    let (at, act) = store.upsert_act(&patch(thread, turn, call, is_new), 5).unwrap();
    match expected {
        Some(found) => assert_eq!((&act.id, at as i64, act.seq), (&found.0, found.2, Some(found.4 as u64))),
        None => {
            assert_eq!((at, act.seq), (turn, Some(next as u64)));
            assert!(before.iter().all(|earlier| earlier.0 != act.id));
        }
    }
    assert_eq!(every_act(store).len(), before.len() + usize::from(expected.is_none()));
}

fn give_tasks(store: &Store, thread: &str, turn: u64, key: &str, refused: &[bool]) {
    let orders = vec![&[] as &[u32]; refused.len() + 1];
    let mut group = request(thread, key, &TaskReport::Each, &orders);
    group.turn = turn;
    let mut plans = plans(&group, DelegateAccess::Commands);
    for (plan, _) in plans.iter_mut().zip(refused).filter(|(_, refused)| **refused) {
        *plan = DelegatePlan::Refused {
            access: DelegateAccess::Commands,
            system_copy: false,
            chosen_mode: None,
            reason: "Unavailable".into(),
        };
    }
    let (_, tasks) = store
        .begin_group(&group, &folder(), &plans, admission(true, 5))
        .unwrap();
    assert_eq!(tasks.len(), plans.len());
    for task in &tasks {
        end(store, task, &TurnState::Done, 6);
    }
}

fn task_places(store: &Store, thread: &str) -> Vec<i64> {
    let mut places = store
        .conn
        .prepare("SELECT t.seq FROM task_groups g JOIN tasks t ON t.group_id=g.id WHERE g.parent_thread=?1 ORDER BY g.seq,t.position")
        .unwrap();
    places
        .query_map([thread], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn activity_lookups_find_what_a_plain_scan_finds(history in histories()) {
        let mut store = store_in_temp("lookups-random");
        for book in BOOKS {
            begin_thread(&store, book, "Book");
            for turn in 1..5 {
                store.conn.execute(
                    "INSERT OR IGNORE INTO turns (thread_id,turn_number,message,state,created_at) VALUES (?1,?2,'Next','done',1)",
                    params![book, turn],
                ).unwrap();
            }
        }
        for (number, step) in history.into_iter().enumerate() {
            match step {
                Step::New(book, turn, call) => record_as_a_scan_would(&store, BOOKS[book], turn, &format!("call-{call}"), true),
                Step::Late(book, turn, call) => record_as_a_scan_would(&store, BOOKS[book], turn, &format!("call-{call}"), false),
                Step::Other(book, turn, other) => {
                    let seq = store.next_activity_seq(BOOKS[book]).unwrap();
                    prop_assert_eq!(seq, scanned_seq(&store, BOOKS[book]));
                    store.conn.execute(OTHERS[other], params![format!("row-{number}"), BOOKS[book], turn as i64, seq]).unwrap();
                }
                Step::Tasks(book, turn, refused) => {
                    prop_assert_eq!(store.next_activity_seq(BOOKS[book]).unwrap(), scanned_seq(&store, BOOKS[book]));
                    give_tasks(&store, BOOKS[book], turn, &format!("tasks-{number}"), &refused);
                }
                Step::EmptyGroup(book, turn) => {
                    store.conn.execute(
                        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                         VALUES (?1,'folder',?2,?3,?1,'hash',1)",
                        params![format!("empty-{number}"), BOOKS[book], turn as i64],
                    ).unwrap();
                }
                Step::Undone(book, turn, call) => {
                    let before = every_act(&store);
                    let undone: Result<(), String> = store.all_or_none("undo", || {
                        record_as_a_scan_would(&store, BOOKS[book], turn, &format!("call-{call}"), false);
                        Err("undone".into())
                    });
                    prop_assert!(undone.is_err());
                    prop_assert_eq!(every_act(&store), before);
                }
                Step::Reopen => {
                    let path = store.path().to_owned();
                    store.close().unwrap();
                    store = Store::open(&path, 6).unwrap();
                }
            }
        }
        for book in BOOKS {
            prop_assert!(task_places(&store, book).is_sorted_by(|earlier, later| earlier < later));
            prop_assert_eq!(store.next_activity_seq(book).unwrap(), scanned_seq(&store, book));
        }
        discard(store);
    }

    #[test]
    fn a_session_lookup_finds_what_a_plain_scan_finds(
        threads in prop::collection::vec((0..4u8, 0..3u8, prop::option::of(0..3u8), 0..3u8), 0..30),
        peers in prop::collection::btree_set(0..3u8, 0..3),
        key in 0..3u8,
        session in 0..4u8,
    ) {
        let store = store_in_temp("lookups-owners");
        let name = |number: u8| if number == 0 { String::new() } else { format!("key-{number}") };
        for (number, (session, instance, moved, key)) in threads.iter().enumerate() {
            store.conn.execute(
                "INSERT INTO threads (id,harness_instance,session_instance,session_continuation_key,harness_session_id,harness_name,mode,title,cwd,created_at,updated_at)
                 VALUES (?1,?2,?3,nullif(?4,''),nullif(?5,'s-0'),'One','ask-first','Book','/tmp',1,2)",
                params![format!("t-{number}"), format!("one-{instance}"), moved.map(|to| format!("one-{to}")), name(*key), format!("s-{session}")],
            ).unwrap();
        }
        let peers: Vec<_> = peers.into_iter().map(|peer| format!("one-{peer}")).collect();
        let expected = threads.iter().position(|(held, instance, moved, held_key)| {
            *held != 0 && *held == session
                && (peers.contains(&format!("one-{}", moved.unwrap_or(*instance))) || key != 0 && *held_key == key)
        });
        let peers: Vec<_> = peers.iter().map(String::as_str).collect();
        let found = store.thread_by_harness_session_for_peers(&peers, &name(key), &format!("s-{session}")).unwrap();
        prop_assert_eq!(found.map(|found| found.0), expected.map(|number| format!("t-{number}")));
        discard(store);
    }
}

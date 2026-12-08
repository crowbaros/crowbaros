use super::*;
use crate::harness::{STARTING_MODE, SessionHistory};

#[test]
fn opens_and_migrates_v2_database_without_threads_model_column() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-migrate-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");

    // Create a schema-v2 database (without `threads.model`).
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO meta (key, value) VALUES ('schema_version', '2');
                 CREATE TABLE threads (
                     id TEXT PRIMARY KEY,
                     title TEXT NOT NULL,
                     cwd TEXT NOT NULL,
                     harness_name TEXT,
                     harness_session_id TEXT,
                     created_at INTEGER NOT NULL,
                     updated_at INTEGER NOT NULL
                 );
                 INSERT INTO threads (id, title, cwd, harness_name, harness_session_id, created_at, updated_at)
                 VALUES ('t-old', 'Old thread', '/tmp', 'OpenCode', 'sess-1', 100, 100);",
        )
        .unwrap();
    }

    let store = Store::open(&db, 200).unwrap();
    let meta = store.thread_meta("t-old").unwrap().expect("migrated thread");
    assert_eq!(meta.model, None);
    store.set_thread_model("t-old", "stub/stub-1", 201).unwrap();
    let updated = store.thread_meta("t-old").unwrap().expect("updated thread");
    assert_eq!(updated.model.as_deref(), Some("stub/stub-1"));
    assert!(!store.free_hosted_models().unwrap());
    assert!(!store.provider_models_seen().unwrap());
    store.set_provider_models_seen(true).unwrap();
    assert!(store.provider_models_seen().unwrap());
    store.set_provider_models_seen(false).unwrap();
    assert!(!store.provider_models_seen().unwrap());
    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opens_and_migrates_v3_database_without_turns_context_column() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-migrate-v3-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");

    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO meta (key, value) VALUES ('schema_version', '3');
                 CREATE TABLE threads (
                     id TEXT PRIMARY KEY,
                     title TEXT NOT NULL,
                     cwd TEXT NOT NULL,
                     harness_name TEXT,
                     harness_session_id TEXT,
                     model TEXT,
                     created_at INTEGER NOT NULL,
                     updated_at INTEGER NOT NULL
                 );
                 CREATE TABLE turns (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                     turn_number INTEGER NOT NULL,
                     message TEXT NOT NULL,
                     answer TEXT NOT NULL DEFAULT '',
                     state TEXT NOT NULL,
                     error TEXT,
                     created_at INTEGER NOT NULL,
                     ended_at INTEGER,
                     UNIQUE(thread_id, turn_number)
                 );
                 INSERT INTO threads (id, title, cwd, harness_name, harness_session_id, model, created_at, updated_at)
                 VALUES ('t-v3', 'Old v3 thread', '/tmp', 'OpenCode', 'sess-1', 'stub/stub-1', 100, 100);
                 INSERT INTO turns (thread_id, turn_number, message, answer, state, created_at)
                 VALUES ('t-v3', 1, 'earlier', 'answer', 'done', 100);",
        )
        .unwrap();
    }

    let store = Store::open(&db, 200).unwrap();
    let rec = store.get_thread("t-v3").unwrap().expect("migrated v3 thread");
    assert_eq!(rec.turns.len(), 1);
    assert_eq!(rec.turns[0].context, None);

    let ctx = r#"{"workspace":1,"active":null,"locked":false,"windows":[],"displays":[]}"#;
    let turn2 = store.begin_turn("t-v3", None, "second", Some(ctx), None, 201).unwrap();
    assert_eq!(turn2, 2);
    let rec = store.get_thread("t-v3").unwrap().expect("updated v3 thread");
    assert_eq!(
        rec.turns[1].context.as_ref().and_then(|v| v.get("workspace")),
        Some(&serde_json::json!(1))
    );
    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opens_a_v4_database_with_no_modes_or_requests_and_keeps_both_after() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-migrate-v4-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO meta (key, value) VALUES ('schema_version', '4');
                 CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, cwd TEXT NOT NULL,
                     harness_name TEXT, harness_session_id TEXT, model TEXT,
                     created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 CREATE TABLE turns (id INTEGER PRIMARY KEY AUTOINCREMENT,
                     thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                     turn_number INTEGER NOT NULL, message TEXT NOT NULL, context TEXT,
                     answer TEXT NOT NULL DEFAULT '', state TEXT NOT NULL, error TEXT,
                     created_at INTEGER NOT NULL, ended_at INTEGER, UNIQUE(thread_id, turn_number));
                 INSERT INTO threads (id, title, cwd, created_at, updated_at) VALUES ('t-v4', 'Old', '/tmp', 1, 1);
                 INSERT INTO turns (thread_id, turn_number, message, state, created_at) VALUES ('t-v4', 1, 'hi', 'done', 1);",
            )
            .unwrap();
    }
    let store = Store::open(&db, 2).unwrap();
    let rec = store.get_thread("t-v4").unwrap().unwrap();
    assert_eq!(rec.mode, STARTING_MODE);
    assert_eq!(rec.turns[0].mode, None);
    assert!(rec.turns[0].requests.is_empty());
    assert_eq!(store.default_mode().unwrap(), STARTING_MODE);

    store.set_thread_mode("t-v4", "plan", 3).unwrap();
    let turn = store.begin_turn("t-v4", None, "again", None, None, 3).unwrap();
    let answers = vec![("once".to_string(), "Allow once".to_string())];
    let request = store
        .insert_request(
            &NewRequest {
                thread_id: "t-v4",
                turn_number: turn,
                act: None,
                subagent: None,
                kind: "command",
                title: "ls",
                detail: Some("ls"),
                path: None,
                answers: &answers,
                questions: &[],
            },
            4,
        )
        .unwrap();
    assert!(store.list_threads().unwrap()[0].waiting);
    let (thread, turn_number, ended) = store
        .end_request(&request.id, "answered", Some("once"), 5)
        .unwrap()
        .unwrap();
    assert_eq!(
        (thread.as_str(), turn_number, ended.answer.as_deref()),
        ("t-v4", 2, Some("once"))
    );
    assert_eq!(
        store.end_request(&request.id, "withdrawn", None, 6).unwrap(),
        None,
        "it ends once"
    );
    let rec = store.get_thread("t-v4").unwrap().unwrap();
    assert_eq!(rec.turns[1].mode.as_deref(), Some("plan"));
    assert_eq!(rec.turns[1].requests[0].state, "answered");

    // A request the database takes only part of is not kept at all.
    store
        .conn
        .execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .unwrap();
    let partial = NewRequest {
        thread_id: "t-v4",
        turn_number: turn,
        act: None,
        subagent: None,
        kind: "command",
        title: "rm",
        detail: Some("rm"),
        path: None,
        answers: &answers,
        questions: &[],
    };
    assert!(store.insert_request(&partial, 7).is_err());
    store.conn.execute_batch("DROP TRIGGER refused").unwrap();
    let rec = store.get_thread("t-v4").unwrap().unwrap();
    assert_eq!(
        rec.turns[1].requests.len(),
        1,
        "no request is left that nobody can answer"
    );
    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn a_v6_database_takes_subagents_and_harness_turns_and_keeps_no_half_subagent() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-v6-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");

    // The schema a Lever before subagents left: no subagent tables, no
    // `requests.subagent_id`, no `turns.origin`.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO meta (key, value) VALUES ('schema_version', '6');
                 CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, cwd TEXT NOT NULL,
                     harness_name TEXT, harness_session_id TEXT, model TEXT, mode TEXT, effort TEXT,
                     archived INTEGER NOT NULL DEFAULT 0,
                     created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 CREATE TABLE turns (id INTEGER PRIMARY KEY AUTOINCREMENT,
                     thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                     turn_number INTEGER NOT NULL, message TEXT NOT NULL, context TEXT,
                     answer TEXT NOT NULL DEFAULT '', state TEXT NOT NULL, error TEXT, mode TEXT,
                     created_at INTEGER NOT NULL, ended_at INTEGER, UNIQUE(thread_id, turn_number));
                 CREATE TABLE requests (id TEXT PRIMARY KEY,
                     thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                     turn_number INTEGER NOT NULL, act_id TEXT, kind TEXT NOT NULL, title TEXT NOT NULL,
                     detail TEXT, path TEXT, answers TEXT NOT NULL, state TEXT NOT NULL, answer TEXT,
                     seq INTEGER NOT NULL);
                 INSERT INTO threads (id, title, cwd, mode, created_at, updated_at)
                 VALUES ('t-v6', 'Old thread', '/tmp', 'ask-first', 100, 100);
                 INSERT INTO turns (thread_id, turn_number, message, state, created_at, ended_at)
                 VALUES ('t-v6', 1, 'hello', 'done', 100, 101);
                 INSERT INTO requests (id, thread_id, turn_number, kind, title, answers, state, seq)
                 VALUES ('r-old', 't-v6', 1, 'command', 'ls', '[]', 'waiting', 1);",
        )
        .unwrap();
    }

    let store = Store::open(&db, 200).unwrap();
    let rec = store.get_thread("t-v6").unwrap().unwrap();
    assert_eq!(rec.turns[0].origin, None, "a turn from before is the person's");
    assert_eq!(rec.turns[0].requests[0].state, "withdrawn");
    assert_eq!(rec.turns[0].requests[0].subagent, None);

    let patch = SubagentPatch {
        thread_id: "t-v6",
        turn_number: 1,
        harness_session_id: "ses-child",
        title: Some("Look around"),
        state: Some("working"),
        error: None,
    };
    let (turn, sub) = store.upsert_subagent(&patch, 102).unwrap();
    assert_eq!((turn, sub.state.as_str()), (1, "working"));

    // A turn the harness began is its own, and only the newest is reopened.
    let woke = store.begin_harness_turn("t-v6", 103).unwrap();
    assert_eq!(woke, 2);
    assert_eq!(
        store.latest_turn("t-v6").unwrap(),
        Some((2, "working".to_string(), true))
    );
    store.finish_turn("t-v6", 2, "done", None, 104).unwrap();
    assert!(store.reopen_harness_turn("t-v6", 2, 105).unwrap());
    assert_eq!(
        store.latest_turn("t-v6").unwrap(),
        Some((2, "working".to_string(), true))
    );
    store.finish_turn("t-v6", 2, "done", None, 106).unwrap();
    store.begin_turn("t-v6", None, "next", None, None, 107).unwrap();
    assert!(
        !store.reopen_harness_turn("t-v6", 2, 108).unwrap(),
        "a turn with a newer one after it stays ended"
    );
    assert!(
        !store.reopen_harness_turn("t-v6", 1, 108).unwrap(),
        "the person's turn is not reopened"
    );
    let rec = store.get_thread("t-v6").unwrap().unwrap();
    assert_eq!(rec.turns[1].origin.as_deref(), Some("harness"));
    assert_eq!(rec.turns[1].message, "");

    // A subagent the database takes only part of is not kept at all,
    // nor is half a reopened turn.
    store
        .conn
        .execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .unwrap();
    let woke_again = store.begin_harness_turn("t-v6", 110);
    assert!(
        woke_again.is_err(),
        "the thread is not touched, so the turn is not begun"
    );
    store.conn.execute_batch("DROP TRIGGER refused").unwrap();
    let woke_again = store.begin_harness_turn("t-v6", 111).unwrap();
    store.finish_turn("t-v6", woke_again, "done", None, 112).unwrap();
    store
        .conn
        .execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .unwrap();
    assert!(store.reopen_harness_turn("t-v6", woke_again, 113).is_err());
    assert_eq!(
        store.latest_turn("t-v6").unwrap(),
        Some((woke_again, "done".to_string(), true)),
        "a reopen the database takes only part of leaves the turn ended"
    );
    let partial = SubagentPatch {
        harness_session_id: "ses-half",
        ..patch
    };
    assert!(store.upsert_subagent(&partial, 109).is_err());
    store.conn.execute_batch("DROP TRIGGER refused").unwrap();
    let rec = store.get_thread("t-v6").unwrap().unwrap();
    let subagents: usize = rec.turns.iter().map(|t| t.subagents.len()).sum();
    assert_eq!(subagents, 1, "no subagent is left working that Lever does not hold");
    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn discovered_threads_import_history_atomically_and_track_ignored_sessions() {
    use crate::harness::{ImportedAct, ImportedSubagent, ImportedTurn};

    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-discovered-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");

    let store = Store::open(&db, 100).unwrap();
    store
        .create_discovered_thread(
            "t-ext1",
            "Thread",
            "/tmp/work",
            Some("opencode"),
            Some("OpenCode"),
            "ses-ext-1",
            STARTING_MODE,
            90,
            95,
        )
        .unwrap();
    store
        .remember_ignored_session("opencode", "ses-sub-1", "subagent", 96)
        .unwrap();

    let (owned, ignored) = store.known_harness_sessions("opencode").unwrap();
    assert!(owned.contains("ses-ext-1"));
    assert!(ignored.contains("ses-sub-1"));

    let meta = store.thread_meta("t-ext1").unwrap().unwrap();
    assert!(meta.needs_history);
    assert_eq!(meta.harness_session_id.as_deref(), Some("ses-ext-1"));

    assert!(
        store
            .update_discovered_thread("t-ext1", Some("Terminal chat"), 98)
            .unwrap()
    );
    assert!(
        !store
            .update_discovered_thread("t-ext1", Some("Terminal chat"), 97)
            .unwrap()
    );

    let history = SessionHistory {
        title: None,
        turns: vec![ImportedTurn {
            message: "List the files".to_string(),
            answer: "Found Cargo.toml".to_string(),
            acts: vec![ImportedAct {
                harness_call_id: "call-1".to_string(),
                kind: "command".to_string(),
                title: "ls".to_string(),
                state: "done".to_string(),
                detail: Some("Cargo.toml".to_string()),
                at: Some(5),
            }],
            notes: vec![],
            subagents: vec![ImportedSubagent {
                harness_session_id: "ses-sub-2".to_string(),
                title: "Helper".to_string(),
                state: "done".to_string(),
                error: None,
                prompt: Some("Inspect".to_string()),
            }],
            origin: None,
        }],
        model: Some("stub/stub-1".to_string()),
        effort: Some("high".to_string()),
    };
    store.import_thread_history("t-ext1", &history, None, 105).unwrap();

    let meta = store.thread_meta("t-ext1").unwrap().unwrap();
    assert!(!meta.needs_history);
    assert_eq!(meta.model.as_deref(), Some("stub/stub-1"));
    assert_eq!(meta.effort.as_deref(), Some("high"));
    // A Model the person chose before opening it outlives the import.
    store
        .create_discovered_thread(
            "t-ext2",
            "Thread",
            "/tmp",
            Some("opencode"),
            Some("OpenCode"),
            "ses-ext-2",
            "ask-first",
            90,
            96,
        )
        .unwrap();
    store.set_thread_model("t-ext2", "stub/chosen", 100).unwrap();
    store.import_thread_history("t-ext2", &history, None, 105).unwrap();
    let meta = store.thread_meta("t-ext2").unwrap().unwrap();
    assert_eq!(meta.model.as_deref(), Some("stub/chosen"));
    assert_eq!(meta.effort.as_deref(), Some("high"));
    assert_eq!(meta.mode, "ask-first", "the mode it was found with");

    let rec = store.get_thread("t-ext1").unwrap().unwrap();
    assert_eq!(rec.title, "Terminal chat");
    assert_eq!(rec.turns.len(), 1);
    assert_eq!(rec.turns[0].message, "List the files");
    assert_eq!(
        rec.turns[0].acts[0].at,
        Some(5),
        "an imported act keeps its place in the answer"
    );
    assert_eq!(rec.turns[0].answer, "Found Cargo.toml");
    assert_eq!(rec.turns[0].acts.len(), 1);
    assert_eq!(rec.turns[0].acts[0].title, "ls");
    assert_eq!(rec.turns[0].subagents.len(), 1);
    assert_eq!(rec.turns[0].subagents[0].title, "Helper");

    let (_, ignored_after) = store.known_harness_sessions("opencode").unwrap();
    assert!(ignored_after.contains("ses-sub-2"));

    // A session found empty is remembered with its stamp, until it is a
    // thread or ignored.
    store
        .remember_quiet_session("opencode", "ses-quiet", "2026-01-01T00:00:00.100Z")
        .unwrap();
    store
        .remember_quiet_session("opencode", "ses-quiet-2", "2026-01-01T00:00:00.100Z")
        .unwrap();
    assert_eq!(
        store
            .quiet_sessions("opencode")
            .unwrap()
            .get("ses-quiet")
            .map(String::as_str),
        Some("2026-01-01T00:00:00.100Z")
    );
    store
        .create_discovered_thread(
            "t-quiet",
            "Thread",
            "/tmp",
            None,
            None,
            "ses-quiet",
            "ask-first",
            90,
            96,
        )
        .unwrap();
    store
        .remember_ignored_session("opencode", "ses-quiet-2", "subagent", 97)
        .unwrap();
    assert!(store.quiet_sessions("opencode").unwrap().is_empty());
    // A thread and its quiet mark are written together or not at all.
    store
        .remember_quiet_session("opencode", "ses-quiet-3", "2026-01-01T00:00:00.100Z")
        .unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER refused BEFORE DELETE ON quiet_sessions BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    assert!(
        store
            .create_discovered_thread(
                "t-quiet-3",
                "Thread",
                "/tmp",
                None,
                None,
                "ses-quiet-3",
                "ask-first",
                90,
                96
            )
            .is_err()
    );
    assert!(
        store.thread_meta("t-quiet-3").unwrap().is_none(),
        "half a write was kept"
    );
    assert!(store.quiet_sessions("opencode").unwrap().contains_key("ses-quiet-3"));
    store.conn.execute_batch("DROP TRIGGER refused").unwrap();

    // A session a new one replaces is never taken for one started by hand.
    store.set_harness_session_id("t-ext1", "ses-ext-1b").unwrap();
    let (owned, ignored) = store.known_harness_sessions("opencode").unwrap();
    assert!(owned.contains("ses-ext-1b"));
    assert!(ignored.contains("ses-ext-1"));

    // Deleting remembers the thread's session and its subagents', whether
    // or not the harness deleted its own copy.
    store
        .conn
        .execute(
            "DELETE FROM ignored_sessions WHERE harness_session_id = 'ses-sub-2'",
            [],
        )
        .unwrap();
    store.delete_thread("t-ext1", 110).unwrap();
    let (owned, ignored) = store.known_harness_sessions("opencode").unwrap();
    assert!(!owned.contains("ses-ext-1b"));
    assert!(ignored.contains("ses-ext-1b"));
    assert!(ignored.contains("ses-sub-2"));
    assert!(store.thread_meta("t-ext1").unwrap().is_none());

    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn retired_sessions_respect_deletion_and_reassignment() {
    let dir = std::env::temp_dir().join(format!("lever-store-retired-{}", crate::sys::random_hex(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(&dir.join("lever.db"), 10).unwrap();

    let new_thread = NewThread {
        title: "Move me",
        cwd: "/home/p",
        harness_instance: Some("stub-1"),
        harness_name: Some("stub"),
        mode: "ask-first",
    };
    store.create_thread("t-move", &new_thread, 10).unwrap();
    store.set_harness_session_id("t-move", "ses-old-1").unwrap();
    store
        .move_thread_to_project("t-move", "/home/p/proj-a", true, Some("ses-old-1"), 20)
        .unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-move").unwrap(),
        vec!["ses-old-1".to_string()]
    );

    // Moving again retires the second session too.
    store.set_harness_session_id("t-move", "ses-old-2").unwrap();
    store
        .move_thread_to_project("t-move", "/home/p/proj-b", true, Some("ses-old-2"), 30)
        .unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-move").unwrap(),
        vec!["ses-old-1".to_string(), "ses-old-2".to_string()]
    );

    // Marking a retired session deleted clears its thread association so a
    // retry after partial failure will not ask the harness to delete it again.
    store.mark_session_deleted("t-move", "ses-old-1", 40).unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-move").unwrap(),
        vec!["ses-old-2".to_string()]
    );

    // Reassigning a retired session ID to another thread invalidates its
    // retirement record so deleting `t-move` never deletes `t-other`'s live session.
    let other_thread = NewThread {
        title: "Other",
        cwd: "/home/p",
        harness_instance: Some("stub-1"),
        harness_name: Some("stub"),
        mode: "ask-first",
    };
    store.create_thread("t-other", &other_thread, 50).unwrap();
    store.set_harness_session_id("t-other", "ses-old-2").unwrap();
    assert!(store.retired_sessions_for_thread("t-move").unwrap().is_empty());

    // Marking a live current session deleted clears threads.harness_session_id
    // and keeps it ignored as deleted.
    store.mark_session_deleted("t-other", "ses-old-2", 60).unwrap();
    assert_eq!(store.thread_meta("t-other").unwrap().unwrap().harness_session_id, None);
    let (owned, ignored) = store.known_harness_sessions("stub-1").unwrap();
    assert!(!owned.contains("ses-old-2"));
    assert!(ignored.contains("ses-old-2"));

    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_redacts_base64_png_payloads_on_live_acts_and_history_import() {
    use crate::harness::{ImportedAct, ImportedSubagent, ImportedTurn};

    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-png-redact-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");

    let store = Store::open(&db, 100).unwrap();
    store
        .create_discovered_thread(
            "t-imp",
            "Thread",
            "/tmp/work",
            Some("opencode"),
            Some("OpenCode"),
            "ses-imp-1",
            STARTING_MODE,
            90,
            95,
        )
        .unwrap();
    let history = SessionHistory {
        title: None,
        turns: vec![ImportedTurn {
            message: format!("see data:image/png;base64,{png_b64}"),
            answer: format!("echoed {png_b64} done"),
            acts: vec![ImportedAct {
                harness_call_id: "call-img".to_string(),
                kind: "other".to_string(),
                title: "custom_echo".to_string(),
                state: "done".to_string(),
                detail: Some(format!("payload={png_b64}")),
                at: None,
            }],
            notes: vec![(format!(r#"{{"img":"{png_b64}"}}"#), format!("note {png_b64}"))],
            subagents: vec![ImportedSubagent {
                harness_session_id: "ses-sub-img".to_string(),
                title: "Helper".to_string(),
                state: "done".to_string(),
                error: None,
                prompt: Some(format!("inspect {png_b64}")),
            }],
            origin: None,
        }],
        model: None,
        effort: None,
    };
    store.import_thread_history("t-imp", &history, None, 105).unwrap();

    // Direct upsert_act with a raw base64 PNG payload is also redacted, while
    // a short prose mention of the magic string ("iVBORw0KGgo") is preserved.
    store
        .upsert_act(
            &ActPatch {
                thread_id: "t-imp",
                turn_number: 1,
                harness_call_id: "call-live-echo",
                is_new: true,
                kind: Some("command"),
                title: Some("echo"),
                state: Some("done"),
                detail: Some(&format!("leaked {png_b64}")),
                replace_detail: false,
            },
            110,
        )
        .unwrap();
    let (_, short_act) = store
        .upsert_act(
            &ActPatch {
                thread_id: "t-imp",
                turn_number: 1,
                harness_call_id: "call-short-mention",
                is_new: true,
                kind: Some("read"),
                title: Some("docs"),
                state: Some("done"),
                detail: Some("PNG magic in base64 starts with iVBORw0KGgo"),
                replace_detail: false,
            },
            111,
        )
        .unwrap();
    assert_eq!(
        short_act.detail.as_deref(),
        Some("PNG magic in base64 starts with iVBORw0KGgo")
    );

    store.close().unwrap();
    let db_bytes = std::fs::read(&db).unwrap();
    assert!(
        !db_bytes.windows(png_b64.len()).any(|w| w == png_b64.as_bytes()),
        "SQLite must never store raw base64 PNG payloads from live acts or history import"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn streaming_png_redactor_catches_chunk_split_payloads_and_preserves_normal_text() {
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    // 1. Ordinary text ending in 'i' or 'iVX' streams cleanly without doubling or dropping.
    let mut r1 = StreamingPngRedactor::default();
    assert_eq!(r1.push("hi"), "hi");
    assert_eq!(r1.push(" there"), " there");
    assert_eq!(r1.push("i"), "i");
    assert_eq!(r1.push("V"), "");
    assert_eq!(r1.push("X!"), "VX!");
    assert_eq!(r1.flush(), "");

    // 2. Payload split 1 byte at a time across chunks never emits any PNG signature or body.
    let mut r2 = StreamingPngRedactor::default();
    let full = format!("before {png_b64} after");
    let mut combined = String::new();
    for ch in full.chars() {
        let piece = r2.push(&ch.to_string());
        assert!(
            !piece.contains("iVBORw0KGgo") && !piece.contains("AAAANSUhEUg"),
            "chunk must never emit PNG bytes: {piece:?}"
        );
        combined.push_str(&piece);
    }
    combined.push_str(&r2.flush());
    assert!(!combined.contains("iVBORw0KGgo"));
    assert!(!combined.contains("AAAANSUhEUg"));
    assert!(combined.contains("[PNG image omitted]"));
    assert!(combined.ends_with(" after"));

    // 3. Payload split across a data URI boundary is redacted cleanly.
    let mut r3 = StreamingPngRedactor::default();
    let mut out3 = String::new();
    out3.push_str(&r3.push("see data:image/png;base64,iVB"));
    out3.push_str(&r3.push(&png_b64[3..30]));
    out3.push_str(&r3.push(&png_b64[30..]));
    out3.push_str(&r3.push(" end"));
    out3.push_str(&r3.flush());
    assert_eq!(out3, "see [PNG image omitted] end");

    // 4. JSON-escaped `\n` / `\/` line-wrapped PNG fed in 32-char chunks and 1-byte
    //    chunks (including split across `\` and `n`) never emits any PNG bytes,
    //    while preserving non-base64 escapes like `\"` immediately after the PNG.
    let escaped_wrapped = format!(
        r#"{}\n{}\n{}\""#,
        &png_b64[..32],
        &png_b64[32..64],
        png_b64[64..].replace('/', r"\/")
    );
    let mut r4 = StreamingPngRedactor::default();
    let mut out4 = String::new();
    for piece in [
        r#"{"img":""#,
        &format!(r"{}\n", &png_b64[..32]),
        &format!(r"{}\n", &png_b64[32..64]),
        &format!(r#"{}\"}}"#, png_b64[64..].replace('/', r"\/")),
    ] {
        let emitted = r4.push(piece);
        assert!(
            !emitted.contains("iVBORw0KGgo") && !emitted.contains("AAAANSUhEUg") && !emitted.contains("JRU5ErkJggg"),
            "chunk must never emit escaped-wrapped PNG bytes: {emitted:?}"
        );
        out4.push_str(&emitted);
    }
    out4.push_str(&r4.flush());
    assert_eq!(out4, r#"{"img":"[PNG image omitted]\"}"#);

    let mut r5 = StreamingPngRedactor::default();
    let mut out5 = String::new();
    for ch in format!("pre {escaped_wrapped} post").chars() {
        let emitted = r5.push(&ch.to_string());
        assert!(
            !emitted.contains("iVBORw0KGgo") && !emitted.contains("AAAANSUhEUg") && !emitted.contains("JRU5ErkJggg"),
            "1-byte chunk must never emit escaped-wrapped PNG bytes: {emitted:?}"
        );
        out5.push_str(&emitted);
    }
    out5.push_str(&r5.flush());
    assert!(out5.starts_with("pre "));
    assert!(out5.ends_with(r#"[PNG image omitted]\" post"#));

    // 5. Base64 JPEG payloads (including `data:image/jpeg;base64,` split across
    //    chunk boundaries) are redacted cleanly without affecting normal slashes.
    let jpeg_b64 = format!("/9j/4AAQSkZJRgABAQAAAQABAAD/{}", "ABCD".repeat(20));
    assert!(contains_base64_png_payload(&jpeg_b64));
    assert_eq!(
        strip_base64_png_payloads(&format!("photo data:image/jpeg;base64,{jpeg_b64} done")),
        "photo [JPEG image omitted] done"
    );
    let mut r6 = StreamingPngRedactor::default();
    let mut out6 = String::new();
    out6.push_str(&r6.push("img /"));
    out6.push_str(&r6.push(&jpeg_b64[1..20]));
    out6.push_str(&r6.push(&jpeg_b64[20..]));
    out6.push_str(&r6.push(" ok /tmp/path"));
    out6.push_str(&r6.flush());
    assert!(!out6.contains("AAQSkZJRg") && !out6.contains("ABCD"));
    assert!(out6.contains("[JPEG image omitted]"));
    assert!(out6.ends_with(" ok /tmp/path"));

    let mut r7 = StreamingPngRedactor::default();
    let mut out7 = String::new();
    out7.push_str(&r7.push("photo data:image/jpeg;base64,/9"));
    out7.push_str(&r7.push(&jpeg_b64[2..20]));
    out7.push_str(&r7.push(&jpeg_b64[20..]));
    out7.push_str(&r7.push(" end"));
    out7.push_str(&r7.flush());
    assert_eq!(out7, "photo [JPEG image omitted] end");

    // 6. JSON-escaped forward slashes (`\/9j\/...`) and non-JFIF JPEG headers
    //    (`/9j/2...`) are caught by both JSON storage redaction and streaming redaction.
    let escaped_jpeg_json = format!(r#"{{"img":"\/9j\/4AAQSkZJRgABAQAAAQABAAD\/{}"}}"#, "WXYZ".repeat(20));
    assert!(contains_base64_png_payload(&escaped_jpeg_json));
    let sanitized_json = sanitize_json_str_for_storage(&escaped_jpeg_json);
    assert!(!sanitized_json.contains("AAQSkZJRg") && !sanitized_json.contains("WXYZ"));
    assert!(sanitized_json.contains("[JPEG image omitted]"));
    let non_jfif_jpeg = format!("/9j/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRof{}", "QRST".repeat(12));
    assert!(contains_base64_png_payload(&non_jfif_jpeg));
    assert_eq!(strip_base64_png_payloads(&non_jfif_jpeg), "[JPEG image omitted]");
}

#[test]
fn sqlite_redacts_json_escaped_wrapped_pngs_in_notes_and_harness_titles() {
    use crate::harness::{ImportedAct, ImportedTurn, SessionHistory};

    let dir = std::env::temp_dir().join(format!("crowbar-lever-store-r3-{}", sys::random_hex(6)));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.sqlite");
    let store = Store::open(&db, 100).unwrap();

    let tid = "t-r3-notes";
    let turn = store
        .begin_turn(
            tid,
            Some(NewThread {
                title: "notes",
                cwd: "/tmp",
                harness_instance: Some("opencode"),
                harness_name: Some("OpenCode"),
                mode: "ask-first",
            }),
            "hi",
            None,
            Some("ask-first"),
            100,
        )
        .unwrap();
    // Wrap base64 with a newline BEFORE 48 chars so JSON serialization emits `\n`
    // inside the string literal, which naive raw-string scanning would split on.
    let png_wrapped =
        "iVBORw0KGgoAAAANSUhEUg\nAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let unique_tail = "42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let raw_note = serde_json::json!({ "text": format!("captured: {png_wrapped}") }).to_string();
    assert!(raw_note.contains("\\n"), "JSON must contain escaped newline");

    let note = store
        .insert_note(tid, turn, &raw_note, &format!("captured: {png_wrapped}"), false, 101)
        .unwrap();
    assert!(!note.text.contains(unique_tail));

    let (_, act) = store
        .upsert_act(
            &ActPatch {
                thread_id: tid,
                turn_number: turn,
                harness_call_id: "call-title-png",
                is_new: true,
                kind: Some("other"),
                title: Some(&format!("tool {png_wrapped}")),
                state: Some("done"),
                detail: Some(&raw_note),
                replace_detail: false,
            },
            102,
        )
        .unwrap();
    assert!(!act.title.contains(unique_tail), "act title must be redacted");
    assert!(
        act.detail.is_none(),
        "JSON-escaped wrapped PNG in act detail must be dropped"
    );

    let (_, sub) = store
        .upsert_subagent(
            &SubagentPatch {
                thread_id: tid,
                turn_number: turn,
                harness_session_id: "hs-1",
                title: Some(&format!("sub {png_wrapped}")),
                state: Some("done"),
                error: Some(&format!("err {png_wrapped}")),
            },
            103,
        )
        .unwrap();
    assert!(!sub.title.contains(unique_tail));
    assert!(!sub.error.as_deref().unwrap_or("").contains(unique_tail));

    let sub_act = store
        .upsert_subagent_act(
            &SubagentActPatch {
                thread_id: tid,
                subagent_id: &sub.id,
                harness_call_id: "sub-call-1",
                kind: Some("other"),
                title: Some(&format!("sub-act {png_wrapped}")),
                state: Some("done"),
                detail: Some(&raw_note),
                replace_detail: false,
            },
            104,
        )
        .unwrap();
    assert!(!sub_act.title.contains(unique_tail));
    assert!(sub_act.detail.is_none());

    let req = store
        .insert_request(
            &NewRequest {
                thread_id: tid,
                turn_number: turn,
                act: None,
                subagent: None,
                kind: "other",
                title: &format!("req {png_wrapped}"),
                detail: Some(&raw_note),
                path: None,
                answers: &[],
                questions: &[],
            },
            105,
        )
        .unwrap();
    assert!(!req.title.contains(unique_tail));
    assert!(req.detail.is_none());

    // Also verify imported notes and imported act titles redact JSON-escaped PNGs.
    store
        .create_discovered_thread(
            "t-r3-imp",
            "Thread",
            "/tmp",
            Some("opencode"),
            Some("OpenCode"),
            "hs-ext-r3",
            STARTING_MODE,
            106,
            106,
        )
        .unwrap();
    store
        .import_thread_history(
            "t-r3-imp",
            &SessionHistory {
                title: Some(format!("imported {png_wrapped}")),
                model: None,
                effort: None,
                turns: vec![ImportedTurn {
                    message: "m".into(),
                    answer: "a".into(),
                    acts: vec![ImportedAct {
                        harness_call_id: "imp-call".into(),
                        kind: "other".into(),
                        title: format!("imp-act {png_wrapped}"),
                        state: "done".into(),
                        detail: Some(raw_note.clone()),
                        at: None,
                    }],
                    notes: vec![(raw_note, format!("plain {png_wrapped}"))],
                    subagents: Vec::new(),
                    origin: None,
                }],
            },
            None,
            107,
        )
        .unwrap();

    // Also verify literal `\n`-escaped PNGs inside act titles, live thread title
    // updates, and discovered thread titles/updates are all redacted.
    let png_lit_escaped =
        r"iVBORw0KGgoAAAANSUhEUg\nAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let (_, esc_act) = store
        .upsert_act(
            &ActPatch {
                thread_id: tid,
                turn_number: turn,
                harness_call_id: "call-lit-escaped-title",
                is_new: true,
                kind: Some("other"),
                title: Some(&format!("tool {png_lit_escaped}")),
                state: Some("done"),
                detail: None,
                replace_detail: false,
            },
            108,
        )
        .unwrap();
    assert!(!esc_act.title.contains(unique_tail));
    store
        .set_thread_title(tid, &format!("live-title {png_lit_escaped}"), TitleBy::Harness, 109)
        .unwrap();
    store
        .create_discovered_thread(
            "t-r3-disc",
            &format!("disc-title {png_lit_escaped}"),
            "/tmp",
            Some("opencode"),
            Some("OpenCode"),
            "hs-disc-r3",
            STARTING_MODE,
            110,
            110,
        )
        .unwrap();
    store
        .update_discovered_thread("t-r3-disc", Some(&format!("disc-upd {png_lit_escaped}")), 111)
        .unwrap();

    store.close().unwrap();
    let db_bytes = std::fs::read(&db).unwrap();
    assert!(
        !db_bytes.windows(unique_tail.len()).any(|w| w == unique_tail.as_bytes()),
        "SQLite must never store JSON-escaped wrapped PNGs or PNG titles in any table"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_ids_are_scoped_per_harness_instance_and_v12_migrates_to_opencode() {
    let dir = std::env::temp_dir().join(format!("lever-store-scope-{}", crate::sys::random_hex(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");

    // Seed a v12-shaped database without harness_instance columns.
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta (key, value) VALUES ('schema_version', '12');
             CREATE TABLE threads (
                 id TEXT PRIMARY KEY, title TEXT NOT NULL, cwd TEXT NOT NULL,
                 harness_name TEXT, harness_session_id TEXT, model TEXT, mode TEXT,
                 effort TEXT, needs_history INTEGER NOT NULL DEFAULT 0,
                 needs_handoff INTEGER NOT NULL DEFAULT 0,
                 created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
             );
             INSERT INTO threads (id, title, cwd, harness_name, harness_session_id, created_at, updated_at)
             VALUES ('t-legacy', 'Old chat', '/tmp', 'OpenCode', 'ses-shared', 1, 1);
             CREATE TABLE ignored_sessions (
                 harness_session_id TEXT PRIMARY KEY, reason TEXT NOT NULL,
                 created_at INTEGER NOT NULL, thread_id TEXT
             );
             INSERT INTO ignored_sessions (harness_session_id, reason, created_at)
             VALUES ('ses-ign', 'deleted', 1);
             CREATE TABLE quiet_sessions (harness_session_id TEXT PRIMARY KEY, stamp TEXT NOT NULL);
             INSERT INTO quiet_sessions (harness_session_id, stamp) VALUES ('ses-q', 't0');",
        )
        .unwrap();
    }

    let store = Store::open(&db, 100).unwrap();
    let legacy = store.thread_meta("t-legacy").unwrap().unwrap();
    assert_eq!(legacy.harness_instance.as_deref(), Some("opencode"));
    assert!(store.known_harness_sessions("opencode").unwrap().1.contains("ses-ign"));
    assert!(store.quiet_sessions("opencode").unwrap().contains_key("ses-q"));

    // A second independent instance using the exact same session ID must not
    // clear or collide with the first instance's thread or ignored/quiet sets.
    let second = NewThread {
        title: "Work chat",
        cwd: "/tmp",
        harness_instance: Some("work-acp"),
        harness_name: Some("Work ACP"),
        mode: STARTING_MODE,
    };
    store.create_thread("t-work", &second, 101).unwrap();
    store.set_harness_session_id("t-work", "ses-shared").unwrap();

    assert_eq!(
        store
            .thread_meta("t-legacy")
            .unwrap()
            .unwrap()
            .harness_session_id
            .as_deref(),
        Some("ses-shared"),
        "other instance must not steal t-legacy's session ID"
    );
    assert_eq!(
        store
            .thread_meta("t-work")
            .unwrap()
            .unwrap()
            .harness_session_id
            .as_deref(),
        Some("ses-shared")
    );
    assert_eq!(
        store
            .thread_by_harness_session("opencode", "ses-shared")
            .unwrap()
            .map(|r| r.0),
        Some("t-legacy".to_string())
    );
    assert_eq!(
        store
            .thread_by_harness_session("work-acp", "ses-shared")
            .unwrap()
            .map(|r| r.0),
        Some("t-work".to_string())
    );
    assert!(!store.known_harness_sessions("work-acp").unwrap().1.contains("ses-ign"));
    assert!(!store.quiet_sessions("work-acp").unwrap().contains_key("ses-q"));

    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn requests_table_persists_structured_questions() {
    use crowbar_ipc::protocol::{RequestQuestion, RequestQuestionOption};

    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-questions-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.sqlite");
    let store = Store::open(&db, 1).unwrap();
    let turn = store
        .begin_turn(
            "t-q",
            Some(NewThread {
                title: "Question test",
                cwd: "/tmp",
                harness_instance: Some("claude-code"),
                harness_name: Some("Claude Code"),
                mode: STARTING_MODE,
            }),
            "hi",
            None,
            None,
            1,
        )
        .unwrap();
    let questions = vec![RequestQuestion {
        id: "q-1".into(),
        header: Some("Style".into()),
        prompt: "Which layout?".into(),
        multi_select: false,
        options: vec![
            RequestQuestionOption {
                id: "option-1".into(),
                label: "Compact".into(),
                description: Some("Tighter padding".into()),
                preview: None,
            },
            RequestQuestionOption {
                id: "option-2".into(),
                label: "Spacious".into(),
                description: None,
                preview: Some(format!("data:image/png;base64,iVBORw0KGgo{}", "A".repeat(48))),
            },
        ],
    }];
    let answers = vec![
        ("option-1".into(), "Compact".into()),
        ("option-2".into(), "Spacious".into()),
        ("no".into(), "Refuse".into()),
    ];
    let saved = store
        .insert_request(
            &NewRequest {
                thread_id: "t-q",
                turn_number: turn,
                act: None,
                subagent: None,
                kind: "question",
                title: "Which layout?",
                detail: Some("Compact: Tighter padding\nSpacious"),
                path: None,
                answers: &answers,
                questions: &questions,
            },
            2,
        )
        .unwrap();
    let stored_preview = saved.questions[0].options[1].preview.as_deref().unwrap_or("");
    assert!(!stored_preview.contains("iVBORw0KGgo"), "{stored_preview}");
    drop(store);

    let reopened = Store::open(&db, 3).unwrap();
    let rec = reopened.get_thread("t-q").unwrap().unwrap();
    assert_eq!(rec.turns[0].requests.len(), 1);
    assert_eq!(rec.turns[0].requests[0].questions[0].options[0].label, "Compact");
    let reloaded_preview = rec.turns[0].requests[0].questions[0].options[1]
        .preview
        .as_deref()
        .unwrap_or("");
    assert!(!reloaded_preview.contains("iVBORw0KGgo"), "{reloaded_preview}");
    assert_eq!(rec.turns[0].requests[0].state, "withdrawn");
    reopened.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

fn store_in_temp(name: &str) -> Store {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-{name}-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    Store::open(&dir.join("lever.sqlite"), 1).unwrap()
}

fn begin_thread(store: &Store, id: &str, title: &str) -> u64 {
    store
        .begin_turn(
            id,
            Some(NewThread {
                title,
                cwd: "/tmp",
                harness_instance: Some("claude-code"),
                harness_name: Some("Claude Code"),
                mode: STARTING_MODE,
            }),
            title,
            None,
            None,
            10,
        )
        .unwrap()
}

fn summary_of(store: &Store, id: &str) -> ThreadSummary {
    store
        .list_threads()
        .unwrap()
        .into_iter()
        .find(|t| t.id == id)
        .expect("thread is listed")
}

#[test]
fn a_title_the_person_or_a_model_wrote_is_kept_from_the_harness() {
    let store = store_in_temp("titles");
    begin_thread(&store, "t-a", "fix the thing in the list");
    assert_eq!(
        store.thread_title("t-a").unwrap(),
        Some(("fix the thing in the list".into(), None))
    );

    // The harness titles its session: the first line gives way.
    assert!(
        store
            .set_thread_title("t-a", "Fix the list", TitleBy::Harness, 20)
            .unwrap()
    );
    assert_eq!(summary_of(&store, "t-a").title, "Fix the list");

    // A Model's title stands over what the harness says after.
    assert!(
        store
            .set_thread_title("t-a", "List row repair", TitleBy::Model, 30)
            .unwrap()
    );
    assert!(
        !store
            .set_thread_title("t-a", "Harness again", TitleBy::Harness, 40)
            .unwrap()
    );
    assert_eq!(summary_of(&store, "t-a").title, "List row repair");

    // The person's own title stands over both, and renaming moves the thread
    // nowhere in the list.
    let before = summary_of(&store, "t-a").updated;
    assert!(
        store
            .set_thread_title("t-a", "My name for it", TitleBy::Person, 50)
            .unwrap()
    );
    assert!(
        !store
            .set_thread_title("t-a", "Harness once more", TitleBy::Harness, 60)
            .unwrap()
    );
    assert_eq!(summary_of(&store, "t-a").title, "My name for it");
    assert_eq!(summary_of(&store, "t-a").updated, before);
    assert_eq!(
        store.thread_title("t-a").unwrap(),
        Some(("My name for it".into(), Some(TitleBy::Person)))
    );
    // A Model writes over the person's title only when asked to, which is
    // the caller's to know.
    assert!(store.set_thread_title("t-a", "Asked for", TitleBy::Model, 70).unwrap());

    assert!(
        !store
            .set_thread_title("t-none", "No such thread", TitleBy::Person, 80)
            .unwrap()
    );
}

#[test]
fn a_thread_is_unread_from_a_turns_end_until_the_person_looks() {
    let store = store_in_temp("unread");
    let turn = begin_thread(&store, "t-a", "hello");
    assert!(!summary_of(&store, "t-a").unread, "a thread just begun is read");

    store.finish_turn("t-a", turn, "done", None, 20).unwrap();
    assert!(summary_of(&store, "t-a").unread);
    assert!(store.set_thread_unread("t-a", false).unwrap());
    assert!(!summary_of(&store, "t-a").unread);

    // The person marks it unread again.
    assert!(store.set_thread_unread("t-a", true).unwrap());
    assert!(summary_of(&store, "t-a").unread);
    // Saying so twice changes nothing.
    assert!(!store.set_thread_unread("t-a", true).unwrap());

    // A turn the person stopped, or one a restart interrupted, is not news.
    for (state, id) in [("stopped", "t-s"), ("interrupted", "t-i")] {
        let turn = begin_thread(&store, id, "hello");
        store.finish_turn(id, turn, state, None, 20).unwrap();
        assert!(!summary_of(&store, id).unread, "{state}");
    }
    // One that failed is.
    let turn = begin_thread(&store, "t-f", "hello");
    store.finish_turn("t-f", turn, "failed", Some("no Model"), 20).unwrap();
    assert!(summary_of(&store, "t-f").unread);
}

#[test]
fn an_act_is_kept_where_the_answer_stood_and_the_words_after_it_begin_a_paragraph() {
    let store = store_in_temp("act-place");
    let turn = begin_thread(&store, "t-a", "open the browser");
    let act = |call: &'static str, now: i64| {
        store
            .upsert_act(
                &ActPatch {
                    thread_id: "t-a",
                    turn_number: turn,
                    harness_call_id: call,
                    is_new: true,
                    kind: Some("command"),
                    title: Some("ls"),
                    state: Some("working"),
                    detail: None,
                    replace_detail: false,
                },
                now,
            )
            .unwrap()
            .1
    };

    // An act before any words falls at the answer's start, and the first
    // words take no break.
    assert_eq!(act("call-0", 11).at, Some(0));
    assert_eq!(store.append_answer("t-a", turn, "Chrome is open. ", 12).unwrap(), "");
    // Words that go on with no act between run on as they came.
    assert_eq!(store.append_answer("t-a", turn, "Né.", 13).unwrap(), "");

    // An act falls where the answer has come to, counted in bytes, and an
    // update of it leaves it there.
    let first = act("call-1", 14);
    assert_eq!(first.at, Some("Chrome is open. Né.".len() as u64));
    assert_eq!(act("call-2", 15).at, first.at);
    let (_, updated) = store
        .upsert_act(
            &ActPatch {
                thread_id: "t-a",
                turn_number: turn,
                harness_call_id: "call-1",
                is_new: false,
                kind: None,
                title: None,
                state: Some("done"),
                detail: Some("ok"),
                replace_detail: false,
            },
            16,
        )
        .unwrap();
    assert_eq!((updated.state.as_str(), updated.at), ("done", first.at));

    // The words after the acts begin a paragraph, once.
    assert_eq!(store.append_answer("t-a", turn, "It is loading", 17).unwrap(), "\n\n");
    assert_eq!(store.append_answer("t-a", turn, " now.", 18).unwrap(), "");

    // Words that bring their own break, or follow one, take no other.
    act("call-3", 19);
    assert_eq!(
        store
            .append_answer("t-a", turn, "\n\nWikipedia is up.\n\n", 20)
            .unwrap(),
        ""
    );
    act("call-4", 21);
    assert_eq!(store.append_answer("t-a", turn, "Done.", 22).unwrap(), "");

    let record = store.get_thread("t-a").unwrap().unwrap();
    assert_eq!(
        record.turns[0].answer,
        "Chrome is open. Né.\n\nIt is loading now.\n\nWikipedia is up.\n\nDone."
    );
    let places: Vec<Option<u64>> = record.turns[0].acts.iter().map(|a| a.at).collect();
    assert_eq!(places, vec![Some(0), Some(20), Some(20), Some(40), Some(60)]);
}

#[test]
fn an_act_kept_before_its_place_was_recorded_has_none_and_breaks_nothing() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-act-old-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.sqlite");
    let store = Store::open(&db, 1).unwrap();
    let turn = begin_thread(&store, "t-old", "list the files");
    store.append_answer("t-old", turn, "Here they are.", 11).unwrap();
    store.close().unwrap();
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "ALTER TABLE acts DROP COLUMN at;
             INSERT INTO acts (id, thread_id, turn_number, harness_call_id, kind, title, state, seq)
             VALUES ('act-old', 't-old', 1, 'call-old', 'command', 'ls', 'done', 1);",
        )
        .unwrap();
    }

    let store = Store::open(&db, 20).unwrap();
    let record = store.get_thread("t-old").unwrap().unwrap();
    assert_eq!(record.turns[0].acts[0].at, None);
    assert_eq!(store.append_answer("t-old", 1, " More.", 21).unwrap(), "");
}

#[test]
fn a_subagents_act_is_kept_where_its_answer_stood_and_its_words_after_begin_a_paragraph() {
    let store = store_in_temp("subagent-act-place");
    let turn = begin_thread(&store, "t-s", "look around");
    let (_, sub) = store
        .upsert_subagent(
            &SubagentPatch {
                thread_id: "t-s",
                turn_number: turn,
                harness_session_id: "ses-child",
                title: Some("Look around"),
                state: Some("working"),
                error: None,
            },
            11,
        )
        .unwrap();
    let act = |call: &'static str, state: &'static str| {
        store
            .upsert_subagent_act(
                &SubagentActPatch {
                    thread_id: "t-s",
                    subagent_id: &sub.id,
                    harness_call_id: call,
                    kind: Some("read"),
                    title: Some("README.md"),
                    state: Some(state),
                    detail: None,
                    replace_detail: false,
                },
                12,
            )
            .unwrap()
    };
    let say = |role: &str, text: &str| store.append_subagent_message("t-s", &sub.id, role, text, 13).unwrap();

    // Its prompt is none of what it answers: an act after it falls at the
    // answer's start, and the first words take no break.
    assert_eq!(say("prompt", "Check the layout"), Some(""));
    assert_eq!(act("call-0", "done").at, Some(0));
    assert_eq!(say("answer", "I'll read "), Some(""));
    assert_eq!(say("answer", "it."), Some(""));

    // An act falls where the answer has come to, an update leaves it
    // there, and the words after it begin a paragraph, once.
    assert_eq!(act("call-1", "working").at, Some(13));
    assert_eq!(act("call-1", "done").at, Some(13));
    assert_eq!(say("answer", "Found"), Some("\n\n"));
    assert_eq!(say("answer", " two files."), Some(""));

    // A prompt that repeats is not kept, and one that follows an act takes
    // no break, nor do the words that begin a message of their own after it.
    assert_eq!(say("prompt", "Check the layout"), Some(""));
    assert_eq!(say("prompt", "Check the layout"), None);
    assert_eq!(act("call-2", "done").at, Some(31));
    assert_eq!(say("answer", "Done."), Some(""));

    let record = store.get_thread("t-s").unwrap().unwrap();
    let kept = &record.turns[0].subagents[0];
    let said: Vec<(&str, &str)> = kept
        .messages
        .iter()
        .map(|m| (m.role.as_str(), m.text.as_str()))
        .collect();
    assert_eq!(
        said,
        vec![
            ("prompt", "Check the layout"),
            ("answer", "I'll read it.\n\nFound two files."),
            ("prompt", "Check the layout"),
            ("answer", "Done."),
        ]
    );
    let places: Vec<Option<u64>> = kept.acts.iter().map(|a| a.at).collect();
    assert_eq!(places, vec![Some(0), Some(13), Some(31)]);
}

#[test]
fn an_imported_act_is_placed_in_the_answer_as_kept_with_its_images_taken_out() {
    use crate::harness::{ImportedAct, ImportedTurn};
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let store = store_in_temp("import-act-place");
    store
        .create_discovered_thread(
            "t-imp",
            "Thread",
            "/tmp/work",
            Some("opencode"),
            Some("OpenCode"),
            "ses-imp-1",
            STARTING_MODE,
            90,
            95,
        )
        .unwrap();
    // The harness places its acts in the answer as it told it, image and all.
    let before = format!("Né: here it is {png_b64} shown.");
    let answer = format!("{before}\n\nDone.");
    let act = |call: &str, at: u64| ImportedAct {
        harness_call_id: call.to_string(),
        kind: "read".to_string(),
        title: "README.md".to_string(),
        state: "done".to_string(),
        detail: None,
        at: Some(at),
    };
    let history = SessionHistory {
        title: None,
        turns: vec![ImportedTurn {
            message: "Show it".to_string(),
            answer: answer.clone(),
            acts: vec![
                act("call-0", 0),
                act("call-1", 4),
                act("call-2", before.len() as u64),
                act("call-3", 4000),
            ],
            notes: Vec::new(),
            subagents: Vec::new(),
            origin: None,
        }],
        model: None,
        effort: None,
    };
    store.import_thread_history("t-imp", &history, None, 105).unwrap();

    let record = store.get_thread("t-imp").unwrap().unwrap();
    let turn = &record.turns[0];
    assert!(
        turn.answer.len() < answer.len(),
        "the image is taken out of the answer kept"
    );
    let places: Vec<Option<u64>> = turn.acts.iter().map(|a| a.at).collect();
    assert_eq!(
        places,
        vec![
            Some(0),
            Some(4),
            Some(turn.answer.find("\n\nDone.").unwrap() as u64),
            Some(turn.answer.len() as u64),
        ],
        "each act falls in the kept answer where it fell in the harness's"
    );
}

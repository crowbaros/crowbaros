mod access;
mod branches;
mod catalogs;
mod copies;
mod discussion;
mod fleet;
mod forks;
mod generated_images;
mod goals;
mod launches;
mod limits;
mod lookups;
mod nested;
mod notes;
mod order;
mod projects;
mod promotion;
mod recovery;
mod related;
mod repeat;
mod resume;
mod retries;
mod returns;
mod scheduled;
mod sides;
mod streaming;
mod thread_reads;
mod videos;
mod viewed_images;
mod work;

fn prepared(path: &str) -> crate::project::PreparedProject {
    crate::project::PreparedProject {
        maker: crate::project::ProjectMaker::Person,
        cwd: path.into(),
        folder: crate::project::Folder {
            path: path.into(),
            identity: path.into(),
        },
        enclosing: Vec::new(),
        created: false,
    }
}

use super::*;
use crate::harness::{STARTING_MODE, SessionHistory};
use crowbar_protocol::lever::{ActState, RequestState, SubagentState, TaskSummary, TurnOrigin, TurnState};
use std::collections::BTreeMap;

impl Store {
    fn stop_tasks(
        &self,
        thread: Option<&str>,
        turn: Option<u64>,
        returns_from: Option<u64>,
    ) -> Result<Vec<(String, String)>, String> {
        self.stop_tasks_and_inputs(thread, turn, returns_from, &[])
    }
}

#[test]
fn a_cross_thread_sender_snapshot_survives_source_deletion() {
    let store = store_in_temp("sender-snapshot");
    for (id, title) in [("source", "Source thread"), ("destination", "Destination thread")] {
        store
            .create_thread(
                id,
                &NewThread {
                    project: None,
                    title,
                    cwd: "/tmp",
                    harness_instance: "opencode",
                    harness_name: "OpenCode",
                    mode: "ask-first",
                },
                1,
            )
            .unwrap();
    }
    store.begin_turn("source", None, "Send this", None, 2).unwrap();
    let source_turn_id = store.message_source("source", 1).unwrap().unwrap();
    store
        .begin_turn_with_attachments(
            "destination",
            None,
            "Received",
            None,
            TurnAttachments {
                sent_by: Some(source_turn_id),
                ..TurnAttachments::default()
            },
            3,
        )
        .unwrap();
    let sender = store.get_thread("destination").unwrap().unwrap().turns[0]
        .sender
        .clone()
        .unwrap();
    assert_eq!(
        (sender.thread.as_str(), sender.title.as_str(), sender.turn),
        ("source", "Source thread", 1)
    );

    store
        .finish_turn("destination", 1, &TurnState::Failed, Some("No session"), 4)
        .unwrap();
    store.delete_thread("source", 5).unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    let reopened = Store::open(&path, 6).unwrap();
    let retried = reopened
        .begin_turn_with_attachments(
            "destination",
            None,
            "Received",
            None,
            TurnAttachments {
                sent_by: reopened.sent_by("destination", 1).unwrap(),
                retried_turn: Some(1),
                from_person: true,
                ..TurnAttachments::default()
            },
            7,
        )
        .unwrap();
    assert_eq!(retried, 2);
    let record = reopened.get_thread("destination").unwrap().unwrap();
    assert_eq!(record.turns.len(), 2);
    for turn in &record.turns {
        assert_eq!(turn.sender.as_ref(), Some(&sender));
        assert_eq!(
            reopened.message_sender("destination", turn.turn).unwrap().as_ref(),
            Some(&sender)
        );
    }
}

#[test]
fn the_choice_of_free_models_and_what_providers_offered_start_off_and_are_kept() {
    let store = store_in_temp("model-choices");
    assert!(!store.free_hosted_models().unwrap());
    for seen in [true, false] {
        store.set_instance_provider_models_seen("opencode", seen).unwrap();
        assert_eq!(store.instance_provider_models_seen("opencode").unwrap(), seen);
        assert!(!store.instance_provider_models_seen("other").unwrap());
    }
}

#[test]
fn a_request_ends_once_and_one_the_database_did_not_take_leaves_nothing_behind() {
    let store = store_in_temp("requests");
    store
        .conn
        .execute_batch(
            "INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, created_at, updated_at) VALUES ('t-book', 'opencode', 'OpenCode', 'ask-first', 'Old', '/tmp', 1, 1);
             INSERT INTO turns (thread_id, turn_number, message, state, created_at) VALUES ('t-book', 1, 'hi', 'done', 1);",
        )
        .unwrap();
    let rec = store.get_thread("t-book").unwrap().unwrap();
    assert_eq!(rec.mode, STARTING_MODE);
    assert_eq!(rec.turns[0].mode, None);
    assert!(rec.turns[0].requests.is_empty());
    assert_eq!(store.default_mode().unwrap(), None);
    for mode in ["ask-first", "auto", "full-access"] {
        store.set_default_mode(Some(mode)).unwrap();
        assert_eq!(store.default_mode().unwrap().as_deref(), Some(mode));
        assert_eq!(store.get_thread("t-book").unwrap().unwrap().mode, STARTING_MODE);
    }
    store.set_default_mode(None).unwrap();
    assert_eq!(store.default_mode().unwrap(), None);

    store.set_thread_mode("t-book", "plan", 3).unwrap();
    let turn = store.begin_turn("t-book", None, "again", None, 3).unwrap();
    let answers = vec![("once".to_string(), "Allow once".to_string())];
    let request = store
        .insert_request(
            &NewRequest {
                thread_id: "t-book",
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
        .end_request(&request.id, &RequestState::Answered, Some("once"), &BTreeMap::new(), 5)
        .unwrap()
        .unwrap();
    assert_eq!(
        (thread.as_str(), turn_number, ended.answer.as_deref()),
        ("t-book", 2, Some("once"))
    );
    assert_eq!(
        store
            .end_request(&request.id, &RequestState::Withdrawn, None, &BTreeMap::new(), 6)
            .unwrap(),
        None,
        "it ends once"
    );
    let rec = store.get_thread("t-book").unwrap().unwrap();
    assert_eq!(rec.turns[1].mode.as_deref(), Some("plan"));
    assert_eq!(rec.turns[1].requests[0].state.as_str(), "answered");

    store
        .conn
        .execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .unwrap();
    let partial = NewRequest {
        thread_id: "t-book",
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
    let rec = store.get_thread("t-book").unwrap().unwrap();
    assert_eq!(
        rec.turns[1].requests.len(),
        1,
        "no request is left that nobody can answer"
    );
}

#[test]
fn a_thread_takes_subagents_and_harness_turns_and_keeps_no_half_subagent() {
    let store = store_in_temp("subagents-and-harness-turns");
    let db = store.path().to_owned();
    store
        .conn
        .execute_batch(
            "INSERT INTO threads (id, harness_instance, harness_name, title, cwd, mode, created_at, updated_at)
             VALUES ('t-book', 'opencode', 'OpenCode', 'Old thread', '/tmp', 'ask-first', 100, 100);
             INSERT INTO turns (thread_id, turn_number, message, state, created_at, ended_at)
             VALUES ('t-book', 1, 'hello', 'done', 100, 101);
             INSERT INTO requests (id, thread_id, turn_number, kind, title, answers, state, seq)
             VALUES ('r-old', 't-book', 1, 'command', 'ls', '[]', 'waiting', 1);",
        )
        .unwrap();
    store.close().unwrap();

    let store = Store::open(&db, 200).unwrap();
    let rec = store.get_thread("t-book").unwrap().unwrap();
    assert_eq!(rec.turns[0].origin, None, "a turn with no origin is the person's");
    assert_eq!(rec.turns[0].requests[0].state.as_str(), "withdrawn");
    assert_eq!(rec.turns[0].requests[0].subagent, None);

    let patch = SubagentPatch {
        origin: crate::store::SubagentOrigin::Launch,
        thread_id: "t-book",
        turn_number: 1,
        harness_session_id: "ses-child",
        title: Some("Look around"),
        state: Some(SubagentState::Working),
        error: None,
    };
    let (turn, sub) = store.upsert_subagent(&patch, 102).unwrap();
    assert_eq!((turn, sub.state.as_str()), (1, "working"));

    let woke = store.begin_harness_turn("t-book", "", 103).unwrap();
    assert_eq!(woke, 2);
    assert_eq!(
        store.latest_turn("t-book").unwrap(),
        Some((2, TurnState::Working, Some(TurnOrigin::Harness)))
    );
    store.finish_turn("t-book", 2, &TurnState::Done, None, 104).unwrap();
    assert!(store.reopen_harness_turn("t-book", 2, 105).unwrap());
    assert_eq!(
        store.latest_turn("t-book").unwrap(),
        Some((2, TurnState::Working, Some(TurnOrigin::Harness)))
    );
    store.finish_turn("t-book", 2, &TurnState::Done, None, 106).unwrap();
    store.begin_turn("t-book", None, "next", None, 107).unwrap();
    assert!(
        !store.reopen_harness_turn("t-book", 2, 108).unwrap(),
        "a turn with a newer one after it stays ended"
    );
    assert!(
        !store.reopen_harness_turn("t-book", 1, 108).unwrap(),
        "the person's turn is not reopened"
    );
    let rec = store.get_thread("t-book").unwrap().unwrap();
    assert_eq!(rec.turns[1].origin.as_ref().map(TurnOrigin::as_str), Some("harness"));
    assert_eq!(rec.turns[1].message, "");

    store
        .conn
        .execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .unwrap();
    let woke_again = store.begin_harness_turn("t-book", "", 110);
    assert!(
        woke_again.is_err(),
        "the thread is not touched, so the turn is not begun"
    );
    store.conn.execute_batch("DROP TRIGGER refused").unwrap();
    let woke_again = store.begin_harness_turn("t-book", "", 111).unwrap();
    store
        .finish_turn("t-book", woke_again, &TurnState::Done, None, 112)
        .unwrap();
    store
        .conn
        .execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .unwrap();
    assert!(store.reopen_harness_turn("t-book", woke_again, 113).is_err());
    assert_eq!(
        store.latest_turn("t-book").unwrap(),
        Some((woke_again, TurnState::Done, Some(TurnOrigin::Harness))),
        "a reopen the database takes only part of leaves the turn ended"
    );
    let partial = SubagentPatch {
        harness_session_id: "ses-half",
        ..patch
    };
    assert!(store.upsert_subagent(&partial, 109).is_err());
    store.conn.execute_batch("DROP TRIGGER refused").unwrap();
    let rec = store.get_thread("t-book").unwrap().unwrap();
    let subagents: usize = rec.turns.iter().map(|t| t.subagents.len()).sum();
    assert_eq!(subagents, 1, "no subagent is left working that Lever does not hold");
    store.close().unwrap();
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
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
            "opencode",
            "OpenCode",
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
            .update_discovered_thread("t-ext1", "/tmp/work", Some("Terminal chat"), 98, false)
            .unwrap()
    );
    assert!(
        !store
            .update_discovered_thread("t-ext1", "/tmp/work", Some("Terminal chat"), 97, false)
            .unwrap()
    );

    let history = SessionHistory {
        title: None,
        turns: vec![ImportedTurn {
            reference: None,
            in_progress: false,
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
                parent: None,
                harness_session_id: "ses-sub-2".to_string(),
                title: "Helper".to_string(),
                state: "done".to_string(),
                error: None,
                prompt: Some("Inspect".to_string()),
                answer: "Read the manifest".to_string(),
                at: Some(5),
                after_acts: Some(1),
                acts: vec![ImportedAct {
                    harness_call_id: "call-1".to_string(),
                    kind: "read".to_string(),
                    title: "Cargo.toml".to_string(),
                    state: "done".to_string(),
                    detail: Some("Contents".to_string()),
                    at: Some(4),
                }],
            }],
            origin: None,
        }],
        model: Some("stub/stub-1".to_string()),
        effort: Some("high".to_string()),
    };
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER refused BEFORE INSERT ON subagent_acts BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    assert!(store.import_thread_history("t-ext1", &history, None, 105).is_err());
    assert!(store.thread_meta("t-ext1").unwrap().unwrap().needs_history);
    assert!(store.get_thread("t-ext1").unwrap().unwrap().turns.is_empty());
    store.conn.execute_batch("DROP TRIGGER refused").unwrap();
    store.import_thread_history("t-ext1", &history, None, 105).unwrap();

    let meta = store.thread_meta("t-ext1").unwrap().unwrap();
    assert!(!meta.needs_history);
    assert_eq!(meta.model.as_deref(), Some("stub/stub-1"));
    assert_eq!(meta.effort.as_deref(), Some("high"));
    store
        .create_discovered_thread(
            "t-ext2",
            "Thread",
            "/tmp",
            "opencode",
            "OpenCode",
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
    let helper = &rec.turns[0].subagents[0];
    assert_eq!(helper.title, "Helper");
    assert_eq!(helper.at, Some(5));
    assert!(helper.seq > rec.turns[0].acts[0].seq);
    assert_eq!(helper.messages[0].text, "Inspect");
    assert_eq!(helper.messages[1].text, "Read the manifest");
    assert_eq!(helper.acts[0].title, "Cargo.toml");
    assert_eq!(helper.acts[0].at, Some(4));

    let (_, ignored_after) = store.known_harness_sessions("opencode").unwrap();
    assert!(ignored_after.contains("ses-sub-2"));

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
            "opencode",
            "OpenCode",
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
                "opencode",
                "OpenCode",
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

    store.set_harness_session_id("t-ext1", "ses-ext-1b").unwrap();
    let (owned, ignored) = store.known_harness_sessions("opencode").unwrap();
    assert!(owned.contains("ses-ext-1b"));
    assert!(ignored.contains("ses-ext-1"));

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
        project: None,
        title: "Move me",
        cwd: "/home/p",
        harness_instance: "stub-1",
        harness_name: "stub",
        mode: "ask-first",
    };
    store.create_thread("t-move", &new_thread, 10).unwrap();
    store.set_harness_session_id("t-move", "ses-old-1").unwrap();
    store
        .move_thread_to_project("t-move", &prepared("/home/p/proj-a"), true, Some("ses-old-1"), 20)
        .unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-move").unwrap(),
        vec![("stub-1".to_string(), "ses-old-1".to_string())]
    );

    store.set_harness_session_id("t-move", "ses-old-2").unwrap();
    store
        .move_thread_to_project("t-move", &prepared("/home/p/proj-b"), true, Some("ses-old-2"), 30)
        .unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-move").unwrap(),
        vec![
            ("stub-1".to_string(), "ses-old-1".to_string()),
            ("stub-1".to_string(), "ses-old-2".to_string()),
        ]
    );

    store.mark_session_deleted("t-move", "ses-old-1", 40).unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-move").unwrap(),
        vec![("stub-1".to_string(), "ses-old-2".to_string())]
    );

    let other_thread = NewThread {
        project: None,
        title: "Other",
        cwd: "/home/p",
        harness_instance: "stub-1",
        harness_name: "stub",
        mode: "ask-first",
    };
    store.create_thread("t-other", &other_thread, 50).unwrap();
    store.set_harness_session_id("t-other", "ses-old-2").unwrap();
    assert!(store.retired_sessions_for_thread("t-move").unwrap().is_empty());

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
            "opencode",
            "OpenCode",
            "ses-imp-1",
            STARTING_MODE,
            90,
            95,
        )
        .unwrap();
    let history = SessionHistory {
        title: None,
        turns: vec![ImportedTurn {
            reference: None,
            in_progress: false,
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
                parent: None,
                harness_session_id: "ses-sub-img".to_string(),
                title: "Helper".to_string(),
                state: "done".to_string(),
                error: None,
                prompt: Some(format!("inspect {png_b64}")),
                answer: format!("look at {png_b64}"),
                acts: vec![ImportedAct {
                    harness_call_id: "call-child".to_string(),
                    kind: "read".to_string(),
                    title: format!("open {png_b64}"),
                    state: "done".to_string(),
                    detail: Some(format!("output={png_b64}")),
                    at: Some(4),
                }],
                at: Some(0),
                after_acts: None,
            }],
            origin: None,
        }],
        model: None,
        effort: None,
    };
    store.import_thread_history("t-imp", &history, None, 105).unwrap();

    store
        .upsert_act(
            &ActPatch {
                thread_id: "t-imp",
                turn_number: 1,
                harness_call_id: "call-live-echo",
                is_new: true,
                kind: Some("command"),
                title: Some("echo"),
                state: Some(&ActState::Done),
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
                state: Some(&ActState::Done),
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

    let mut r1 = StreamingPngRedactor::default();
    assert_eq!(r1.push("hi"), "hi");
    assert_eq!(r1.push(" there"), " there");
    assert_eq!(r1.push("i"), "i");
    assert_eq!(r1.push("V"), "");
    assert_eq!(r1.push("X!"), "VX!");
    assert_eq!(r1.flush(), "");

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

    let mut r3 = StreamingPngRedactor::default();
    let mut out3 = String::new();
    out3.push_str(&r3.push("see data:image/png;base64,iVB"));
    out3.push_str(&r3.push(&png_b64[3..30]));
    out3.push_str(&r3.push(&png_b64[30..]));
    out3.push_str(&r3.push(" end"));
    out3.push_str(&r3.flush());
    assert_eq!(out3, "see [PNG image omitted] end");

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
                project: None,
                title: "notes",
                cwd: "/tmp",
                harness_instance: "opencode",
                harness_name: "OpenCode",
                mode: "ask-first",
            }),
            "hi",
            Some("ask-first"),
            100,
        )
        .unwrap();
    // Break before 48 chars so JSON `\n` splits the base64 run before the threshold.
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
                state: Some(&ActState::Done),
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
                origin: crate::store::SubagentOrigin::Launch,
                thread_id: tid,
                turn_number: turn,
                harness_session_id: "hs-1",
                title: Some(&format!("sub {png_wrapped}")),
                state: Some(SubagentState::Done),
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
                state: Some(&ActState::Done),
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

    store
        .create_discovered_thread(
            "t-r3-imp",
            "Thread",
            "/tmp",
            "opencode",
            "OpenCode",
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
                    reference: None,
                    in_progress: false,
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
                state: Some(&ActState::Done),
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
            "opencode",
            "OpenCode",
            "hs-disc-r3",
            STARTING_MODE,
            110,
            110,
        )
        .unwrap();
    store
        .update_discovered_thread(
            "t-r3-disc",
            "/tmp",
            Some(&format!("disc-upd {png_lit_escaped}")),
            111,
            false,
        )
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
fn session_ids_are_scoped_per_harness_instance() {
    let store = store_in_temp("session-scope");
    store
        .conn
        .execute_batch(
            "INSERT INTO threads (id, mode, title, cwd, harness_instance, harness_name, harness_session_id, created_at, updated_at)
             VALUES ('t-first', 'ask-first', 'First chat', '/tmp', 'opencode', 'OpenCode', 'ses-shared', 1, 1);
             INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at)
             VALUES ('opencode', 'ses-ign', 'deleted', 1);
             INSERT INTO quiet_sessions (harness_instance, harness_session_id, stamp) VALUES ('opencode', 'ses-q', 't0');",
        )
        .unwrap();
    assert!(store.known_harness_sessions("opencode").unwrap().1.contains("ses-ign"));
    assert!(store.quiet_sessions("opencode").unwrap().contains_key("ses-q"));

    let second = NewThread {
        project: None,
        title: "Work chat",
        cwd: "/tmp",
        harness_instance: "work-acp",
        harness_name: "Work ACP",
        mode: STARTING_MODE,
    };
    store.create_thread("t-work", &second, 101).unwrap();
    store.set_harness_session_id("t-work", "ses-shared").unwrap();

    assert_eq!(
        store
            .thread_meta("t-first")
            .unwrap()
            .unwrap()
            .harness_session_id
            .as_deref(),
        Some("ses-shared"),
        "other instance must not steal t-first's session ID"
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
        Some("t-first".to_string())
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
}

#[test]
fn requests_table_persists_structured_questions() {
    use crowbar_protocol::lever::{RequestQuestion, RequestQuestionOption};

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
                project: None,
                title: "Question test",
                cwd: "/tmp",
                harness_instance: "claude-code",
                harness_name: "Claude Code",
                mode: STARTING_MODE,
            }),
            "hi",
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
        answer: None,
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
    assert_eq!(rec.turns[0].requests[0].state.as_str(), "withdrawn");
    reopened.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

fn two_questions(planted: Option<&str>) -> Vec<crowbar_protocol::lever::RequestQuestion> {
    use crowbar_protocol::lever::{RequestQuestion, RequestQuestionOption};
    let option = |id: &str, label: &str| RequestQuestionOption {
        id: id.into(),
        label: label.into(),
        description: None,
        preview: None,
    };
    vec![
        RequestQuestion {
            id: "q-1".into(),
            header: Some("Checks".into()),
            prompt: "Which checks?".into(),
            multi_select: true,
            options: vec![option("option-1", "Clippy"), option("option-2", "Tests")],
            answer: planted.map(str::to_owned),
        },
        RequestQuestion {
            id: "q-2".into(),
            header: None,
            prompt: "Anything else?".into(),
            multi_select: false,
            options: Vec::new(),
            answer: planted.map(str::to_owned),
        },
    ]
}

#[test]
fn each_question_keeps_its_whole_answer_across_a_reopen_and_a_new_request_carries_none() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-question-answers-{}-{}",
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
                project: None,
                title: "Question test",
                cwd: "/tmp",
                harness_instance: "work",
                harness_name: "Work",
                mode: STARTING_MODE,
            }),
            "hi",
            None,
            1,
        )
        .unwrap();
    let skip = vec![("no".to_string(), "Skip".to_string())];
    let asked = two_questions(Some("planted"));
    let ask = |now| {
        store
            .insert_request(
                &NewRequest {
                    thread_id: "t-q",
                    turn_number: turn,
                    act: None,
                    subagent: None,
                    kind: "question",
                    title: "Question",
                    detail: None,
                    path: None,
                    answers: &skip,
                    questions: &asked,
                },
                now,
            )
            .unwrap()
    };
    let (answered, skipped, withdrawn) = (ask(2), ask(3), ask(4));
    assert_eq!(
        answered.questions,
        two_questions(None),
        "a new request carries no answer"
    );

    let typed = format!("{} end", "A long typed answer. ".repeat(60));
    assert!(typed.chars().count() > 1000);
    let by_question = BTreeMap::from([
        ("q-1".to_string(), "Clippy, Tests".to_string()),
        ("q-2".to_string(), typed.clone()),
        ("q-9".to_string(), "No such question".to_string()),
    ]);
    let (_, _, ended) = store
        .end_request(
            &answered.id,
            &RequestState::Answered,
            Some("Checks: Clippy, Tests; Anything else?: A long…"),
            &by_question,
            5,
        )
        .unwrap()
        .unwrap();
    assert_eq!(ended.questions[0].answer.as_deref(), Some("Clippy, Tests"));
    assert_eq!(ended.questions[1].answer.as_deref(), Some(typed.as_str()));
    assert_eq!(
        ended.answer.as_deref(),
        Some("Checks: Clippy, Tests; Anything else?: A long…")
    );
    let (_, _, declined) = store
        .end_request(&skipped.id, &RequestState::Answered, Some("no"), &BTreeMap::new(), 6)
        .unwrap()
        .unwrap();
    assert_eq!(declined.questions, two_questions(None));
    let (_, _, gone) = store
        .end_request(&withdrawn.id, &RequestState::Withdrawn, None, &BTreeMap::new(), 7)
        .unwrap()
        .unwrap();
    assert_eq!(gone.questions, two_questions(None));
    assert_eq!(
        store
            .end_request(&answered.id, &RequestState::Answered, Some("again"), &by_question, 8)
            .unwrap(),
        None,
        "it ends once"
    );
    drop(store);

    let reopened = Store::open(&db, 9).unwrap();
    let rec = reopened.get_thread("t-q").unwrap().unwrap();
    assert_eq!(rec.turns[0].requests, [ended, declined, gone]);
    reopened.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn questions_recorded_without_answers_still_load_with_the_answer_the_request_kept() {
    let store = store_in_temp("old-questions");
    store
        .begin_turn(
            "t-old",
            Some(NewThread {
                project: None,
                title: "Old questions",
                cwd: "/tmp",
                harness_instance: "work",
                harness_name: "Work",
                mode: STARTING_MODE,
            }),
            "hi",
            None,
            1,
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO requests(id,thread_id,turn_number,kind,title,answers,questions,state,answer,seq)
             VALUES ('r-old','t-old',1,'question','The agent has 2 questions.','[[\"no\",\"Skip\"]]',?1,
                     'answered','Pick a fruit: Pear; Choose colors: Red, Blue',1)",
            params![
                r#"[{"id":"q1","prompt":"Pick a fruit","multi_select":false,"options":[{"id":"Pear","label":"Pear"}]},
                    {"id":"q2","prompt":"Choose colors","multi_select":true,"options":[{"id":"Red","label":"Red"}]}]"#
            ],
        )
        .unwrap();
    let rec = store.get_thread("t-old").unwrap().unwrap();
    let request = &rec.turns[0].requests[0];
    assert_eq!(
        request.answer.as_deref(),
        Some("Pick a fruit: Pear; Choose colors: Red, Blue")
    );
    assert_eq!(request.questions.len(), 2);
    assert_eq!(request.questions[1].prompt, "Choose colors");
    assert!(request.questions.iter().all(|q| q.answer.is_none()));
    assert!(
        request
            .questions
            .iter()
            .all(|q| serde_json::to_value(q).unwrap().get("answer").is_none())
    );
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

fn discard(store: Store) {
    let folder = store.path().parent().unwrap().to_owned();
    store.close().unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn cleanup_io_a_large_commit_leaves_the_checkpoint_to_a_worker() {
    let mut store = store_in_temp("checkpoint");
    store.start_checkpoints().unwrap();
    let progress = |store: &Store| {
        store
            .conn
            .query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |row| {
                Ok((row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
            })
            .unwrap()
    };
    let (_, before) = progress(&store);
    store
        .conn
        .execute_batch("CREATE TABLE payload(bytes BLOB); INSERT INTO payload VALUES(zeroblob(5000000));")
        .unwrap();
    let (pages, done) = progress(&store);
    assert!(pages > 1000);
    assert_eq!(
        done, before,
        "the committing thread copied pages back into the database"
    );
    store.schedule_checkpoint();
    store.conn.finish_checkpoints();
    assert_eq!(progress(&store), (pages, pages));
    let path = store.path().to_owned();
    store.close().unwrap();
    let reopened = Store::open(&path, 2).unwrap();
    let size: i64 = reopened
        .conn
        .query_row("SELECT length(bytes) FROM payload", [], |row| row.get(0))
        .unwrap();
    assert_eq!(size, 5000000);
    discard(reopened);
}

#[test]
fn sqlite_is_built_without_shared_memory_statistics_or_a_shared_page_cache() {
    let store = store_in_temp("sqlite-build");
    let options: Vec<String> = store
        .conn
        .prepare("PRAGMA compile_options")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let has = |option: &str| options.iter().any(|one| one == option);
    assert!(
        has("DEFAULT_MEMSTATUS=0") && !has("ENABLE_MEMORY_MANAGEMENT"),
        "SQLite was built without .cargo/config.toml, which Cargo reads when it starts inside the repository: {options:?}"
    );
    discard(store);
}

const PROJECT_LIMIT: u8 = crowbar_protocol::lever::DelegationSettings::DEFAULT_PER_PROJECT;

fn admission(by_person: bool, now: i64) -> Admission {
    Admission {
        by_person,
        limits: BranchLimits::default(),
        project_limit: PROJECT_LIMIT,
        now,
    }
}

fn begin_thread(store: &Store, id: &str, title: &str) -> u64 {
    store
        .begin_turn(
            id,
            Some(NewThread {
                project: None,
                title,
                cwd: "/tmp",
                harness_instance: "claude-code",
                harness_name: "Claude Code",
                mode: STARTING_MODE,
            }),
            title,
            None,
            10,
        )
        .unwrap()
}

#[test]
fn machine_activity_keeps_only_session_totals_when_the_next_turn_has_no_report() {
    use crowbar_protocol::lever::{ActivityUsage, ReportedTokens, UsageAmount};
    let store = store_in_temp("session-usage");
    for (id, tokens) in [
        ("first", Some(ReportedTokens::Session(31))),
        ("second", Some(ReportedTokens::Result(13))),
        ("third", None),
    ] {
        let turn = begin_thread(&store, id, "Review");
        store.set_harness_session_id(id, id).unwrap();
        let report = ActivityUsage {
            tokens,
            session_cost: UsageAmount::new(0.25, "USD"),
            result_estimate: UsageAmount::new(0.08, "USD"),
        };
        store.record_usage(id, id, report.clone()).unwrap();
        store.finish_turn(id, turn, &TurnState::Done, None, 15).unwrap();
        assert_eq!(store.activity_usage().unwrap()[id], report);
        store.begin_turn(id, None, "Next", None, 20).unwrap();
        let usage = store.activity_usage().unwrap().remove(id).unwrap();
        assert_eq!(usage.session_cost, report.session_cost);
        assert_eq!(usage.tokens, tokens.filter(|v| matches!(v, ReportedTokens::Session(_))));
        assert_eq!(usage.result_estimate, None);
        store.set_harness_session_id(id, &format!("{id}-new")).unwrap();
        assert!(!store.activity_usage().unwrap().contains_key(id));
    }
}

#[test]
fn private_delivery_records_only_one_final_outcome_even_if_recovery_runs_again() {
    let store = store_in_temp("private-delivery");
    let thread = "t-sign-in";
    let turn = begin_thread(&store, thread, "Sign in");
    let request = NewRequest {
        thread_id: thread,
        turn_number: turn,
        act: None,
        subagent: None,
        kind: crate::mcp::TOOL_REQUEST_SECRET,
        title: "Device code",
        detail: None,
        path: None,
        answers: &[],
        questions: &[],
    };
    for (steps, reason) in [
        (&[][..], Some("restarted")),
        (&["delivering"], Some("uncertain")),
        (&["delivering", "submitted"], Some("restarted")),
        (&["delivering", "submitted", "delivering", "provided"], None),
        (&["delivering", "undelivered"], Some("undelivered")),
        (&["undelivered"], Some("undelivered")),
        (&["delivering", "uncertain"], Some("uncertain")),
    ] {
        let id = store.insert_request(&request, 11).unwrap().id;
        assert!(store.private_delivery(&id, "provided").unwrap().is_none());
        store
            .end_request(&id, &RequestState::Answered, Some("submitted"), &BTreeMap::new(), 12)
            .unwrap()
            .unwrap();
        assert!(store.private_delivery(&id, "provided").unwrap().is_none());
        for answer in steps {
            assert!(store.private_outcomes(thread).unwrap().is_none());
            let (_, _, receipt) = store.private_delivery(&id, answer).unwrap().unwrap();
            assert_eq!(receipt.answer.as_deref(), Some(*answer));
            assert!(receipt.secret.is_none());
            if *answer == "delivering" {
                for unsent in [
                    "delivering",
                    "stopped",
                    "archived",
                    "timed_out",
                    "access_changed",
                    "model_changed",
                    "session_changed",
                    "goal_changed",
                ] {
                    assert!(store.private_delivery(&id, unsent).unwrap().is_none());
                }
            }
        }
        store.withdraw_all_waiting().unwrap();
        store.withdraw_all_waiting().unwrap();
        assert!(store.private_delivery(&id, "delivering").unwrap().is_none());
        let outcome = store.private_outcomes(thread).unwrap();
        if let Some(reason) = reason {
            let (outcomes, ids) = outcome.unwrap();
            let record: serde_json::Value = serde_json::from_str(&outcomes).unwrap();
            assert_eq!(
                record,
                serde_json::json!([{"request":id, "turn":turn,
                "label":"Device code", "outcome":reason}])
            );
            store.clear_private_outcomes(thread, &ids).unwrap();
        } else {
            assert!(outcome.is_none());
        }
        assert!(store.private_outcomes(thread).unwrap().is_none());
    }
}

#[test]
fn a_turn_reference_requires_a_recorded_turn() {
    let store = store_in_temp("turn-reference");
    let turn = begin_thread(&store, "parent", "Parent");
    assert!(store.bind_turn_reference("parent", turn + 1, "missing").is_err());
    store.bind_turn_reference("parent", turn, "recorded").unwrap();
    assert_eq!(store.turn_references("parent").unwrap(), ["recorded"]);
}

#[test]
fn effective_access_survives_restart_and_a_new_choice_replaces_the_ceiling() {
    let dir = std::env::temp_dir().join(format!("crowbar-lever-access-{}", crate::sys::random_hex(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("lever.db");
    let store = Store::open(&db, 1).unwrap();
    let turn = begin_thread(&store, "t-access", "Access");
    store.set_harness_session_id("t-access", "first").unwrap();
    store
        .set_effective_access(
            "t-access",
            Some(turn),
            ("read-only", None),
            "workspace-write",
            "/tmp",
            Some("first"),
        )
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&db, 2).unwrap();
    let thread = store.get_thread("t-access").unwrap().unwrap();
    assert_eq!(thread.mode, "read-only");
    assert_eq!(thread.turns[0].mode.as_deref(), Some("read-only"));
    assert_eq!(
        store.access_config("t-access").unwrap(),
        Some(("workspace-write".into(), "/tmp".into()))
    );
    store
        .set_effective_access(
            "t-access",
            None,
            ("choose-access", None),
            "workspace-write",
            "/tmp",
            None,
        )
        .unwrap();
    let thread = store.get_thread("t-access").unwrap().unwrap();
    assert_eq!(thread.mode, "choose-access");
    assert_eq!(store.access_config("t-access").unwrap(), None);
    assert_eq!(thread.turns[0].mode.as_deref(), Some("read-only"));
    store.set_thread_mode("t-access", "workspace-write", 3).unwrap();
    assert_eq!(store.access_config("t-access").unwrap(), None);
    store.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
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

    assert!(
        store
            .set_thread_title("t-a", "Fix the list", TitleBy::Harness, 20)
            .unwrap()
    );
    assert_eq!(summary_of(&store, "t-a").title, "Fix the list");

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

    store.finish_turn("t-a", turn, &TurnState::Done, None, 20).unwrap();
    assert!(summary_of(&store, "t-a").unread);
    assert!(store.set_thread_unread("t-a", false).unwrap());
    assert!(!summary_of(&store, "t-a").unread);

    assert!(store.set_thread_unread("t-a", true).unwrap());
    assert!(summary_of(&store, "t-a").unread);
    assert!(!store.set_thread_unread("t-a", true).unwrap());

    for (state, id) in [(TurnState::Stopped, "t-s"), (TurnState::Interrupted, "t-i")] {
        let turn = begin_thread(&store, id, "hello");
        store.finish_turn(id, turn, &state, None, 20).unwrap();
        assert!(!summary_of(&store, id).unread, "{state}");
    }
    let turn = begin_thread(&store, "t-f", "hello");
    store
        .finish_turn("t-f", turn, &TurnState::Failed, Some("no Model"), 20)
        .unwrap();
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
                    state: Some(&ActState::Working),
                    detail: None,
                    replace_detail: false,
                },
                now,
            )
            .unwrap()
            .1
    };

    assert_eq!(act("call-0", 11).at, Some(0));
    assert_eq!(store.append_answer("t-a", turn, "Chrome is open. ", 12).unwrap(), "");
    assert_eq!(store.append_answer("t-a", turn, "Né.", 13).unwrap(), "");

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
                state: Some(&ActState::Done),
                detail: Some("ok"),
                replace_detail: false,
            },
            16,
        )
        .unwrap();
    assert_eq!((updated.state.as_str(), updated.at), ("done", first.at));

    assert_eq!(store.append_answer("t-a", turn, "It is loading", 17).unwrap(), "\n\n");
    assert_eq!(store.append_answer("t-a", turn, " now.", 18).unwrap(), "");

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
fn an_act_with_no_recorded_place_has_none_and_breaks_nothing() {
    let store = store_in_temp("act-without-place");
    let turn = begin_thread(&store, "t-old", "list the files");
    store.append_answer("t-old", turn, "Here they are.", 11).unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO acts (id, thread_id, turn_number, harness_call_id, kind, title, state, seq)
             VALUES ('act-old', 't-old', 1, 'call-old', 'command', 'ls', 'done', 1);",
        )
        .unwrap();
    let record = store.get_thread("t-old").unwrap().unwrap();
    assert_eq!(record.turns[0].acts[0].at, None);
    assert_eq!(store.append_answer("t-old", 1, " More.", 21).unwrap(), "");
}

#[test]
fn reading_one_subagents_messages_skips_other_subagents_and_needs_no_sort() {
    let store = store_in_temp("subagent-messages");
    begin_thread(&store, "t-1", "Review");
    store
        .conn
        .execute_batch(
            "INSERT INTO subagents (id, harness_instance, thread_id, turn_number, harness_session_id, title, state, created_at, seq) VALUES
             ('s-1', 'opencode', 't-1', 1, 'session-a', 'Review', 'done', 10, 1),
             ('s-2', 'opencode', 't-1', 1, 'session-b', 'Check', 'done', 10, 2);
             INSERT INTO subagent_messages (subagent_id, role, text, seq) VALUES
             ('s-1', 'answer', 'Found', 2),
             ('s-2', 'answer', 'Done', 1),
             ('s-1', 'prompt', 'Review', 1);",
        )
        .unwrap();

    let check = |store: &Store| {
        for (sql, expected) in [
            (subagents::MESSAGES, vec!["Review", "Found"]),
            (subagents::LAST_MESSAGE, vec!["Found"]),
        ] {
            let mut stmt = store.conn.prepare(sql).unwrap();
            let messages = stmt
                .query_map(["s-1"], |row| row.get::<_, String>("text"))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(messages, expected);
            assert_eq!(stmt.get_status(rusqlite::StatementStatus::FullscanStep), 0, "{sql}");
            assert_eq!(stmt.get_status(rusqlite::StatementStatus::Sort), 0, "{sql}");
        }
    };
    check(&store);
    let path = store.path().to_owned();
    store.close().unwrap();
    let reopened = Store::open(&path, 11).unwrap();
    check(&reopened);
    reopened
        .append_subagent_message("t-1", "s-1", "answer", " it.", false, 12)
        .unwrap();
    let thread = reopened.get_thread("t-1").unwrap().unwrap();
    let children = &thread.turns[0].subagents;
    assert_eq!(children[0].messages[1].text, "Found it.");
    assert_eq!(children[1].messages[0].text, "Done");
}

#[test]
fn a_subagents_act_is_kept_where_its_answer_stood_and_its_words_after_begin_a_paragraph() {
    let store = store_in_temp("subagent-act-place");
    let turn = begin_thread(&store, "t-s", "look around");
    let (_, sub) = store
        .upsert_subagent(
            &SubagentPatch {
                origin: crate::store::SubagentOrigin::Launch,
                thread_id: "t-s",
                turn_number: turn,
                harness_session_id: "ses-child",
                title: Some("Look around"),
                state: Some(SubagentState::Working),
                error: None,
            },
            11,
        )
        .unwrap();
    let act = |call: &'static str, state: &'static str| {
        let state = ActState::from(state);
        store
            .upsert_subagent_act(
                &SubagentActPatch {
                    thread_id: "t-s",
                    subagent_id: &sub.id,
                    harness_call_id: call,
                    kind: Some("read"),
                    title: Some("README.md"),
                    state: Some(&state),
                    detail: None,
                    replace_detail: false,
                },
                12,
            )
            .unwrap()
    };
    let say = |role: &str, text: &str| {
        let stored = store.append_subagent_message("t-s", &sub.id, role, text, false, 13);
        stored.unwrap().map(|(lead, _)| lead)
    };

    assert_eq!(say("prompt", "Check the layout"), Some(""));
    assert_eq!(act("call-0", "done").at, Some(0));
    assert_eq!(say("answer", "I'll read "), Some(""));
    assert_eq!(say("answer", "it."), Some(""));

    assert_eq!(act("call-1", "working").at, Some(13));
    assert_eq!(act("call-1", "done").at, Some(13));
    assert_eq!(say("answer", "Found"), Some("\n\n"));
    assert_eq!(say("answer", " two files."), Some(""));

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
            "opencode",
            "OpenCode",
            "ses-imp-1",
            STARTING_MODE,
            90,
            95,
        )
        .unwrap();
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
            reference: None,
            in_progress: false,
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

#[test]
fn zero_turn_thread_initializes_session_instance_only_on_first_turn_or_discovery() {
    let store = store_in_temp("zero-turn-session-instance");

    store
        .create_thread(
            "t-zero",
            &NewThread {
                project: None,
                title: "Draft",
                cwd: "/tmp",
                harness_instance: "opencode",
                harness_name: "OpenCode",
                mode: "ask-first",
            },
            10,
        )
        .unwrap();

    let meta = store.thread_meta("t-zero").unwrap().unwrap();
    assert_eq!(meta.harness_instance, "opencode");
    assert_eq!(meta.session_instance, None);
    assert_eq!(meta.pending_move, None);

    store
        .set_thread_target_same_session(
            "t-zero",
            &SameSessionTarget {
                harness_instance: Some("claude-code"),
                harness_name: Some("Claude Code"),
                model: Some("claude-sonnet-4"),
                mode: Some("plan"),
                mode_named: false,
                effort: Some("high"),
            },
            11,
        )
        .unwrap();
    let switched = store.thread_meta("t-zero").unwrap().unwrap();
    assert_eq!(switched.harness_instance, "claude-code");
    assert_eq!(switched.session_instance, None);
    assert_eq!(switched.pending_move, None);

    let turn = store
        .begin_turn_with_attachments("t-zero", None, "hello", None, TurnAttachments::default(), 12)
        .unwrap();
    assert_eq!(turn, 1);
    let after_turn = store.thread_meta("t-zero").unwrap().unwrap();
    assert_eq!(after_turn.session_instance.as_deref(), Some("claude-code"));
    assert_eq!(after_turn.pending_move, None);

    store
        .create_discovered_thread_with_key(&NewDiscoveredThread {
            id: "t-disc-ck",
            title: "External",
            cwd: "/tmp",
            harness_instance: "claude-code",
            session_continuation_key: Some("claude:home:/home/p/.claude"),
            harness_name: "Claude Code",
            harness_session_id: "ses-ext",
            mode: "ask-first",
            created: 13,
            updated: 13,
        })
        .unwrap();
    let disc = store.thread_meta("t-disc-ck").unwrap().unwrap();
    assert_eq!(disc.session_instance.as_deref(), Some("claude-code"));
    assert_eq!(
        disc.session_continuation_key.as_deref(),
        Some("claude:home:/home/p/.claude")
    );
}

#[test]
fn a_relocation_respects_the_original_store_folder_and_persons_project_choice() {
    let store = store_in_temp("relocation");
    store
        .create_discovered_thread_with_key(&NewDiscoveredThread {
            id: "t-disc",
            title: "External",
            cwd: "/first",
            harness_instance: "claude-code",
            session_continuation_key: Some("store-a"),
            harness_name: "Claude Code",
            harness_session_id: "session",
            mode: STARTING_MODE,
            created: 1,
            updated: 1,
        })
        .unwrap();
    let relocate = |key: &str, previous: &str, cwd: &str| {
        store
            .relocate_discovered_thread("t-disc", key, &[previous.into()], cwd)
            .unwrap()
    };
    assert!(!relocate("store-b", "/first", "/second"));
    assert!(!relocate("store-a", "/unrelated", "/second"));
    store
        .conn
        .execute(
            "UPDATE threads SET project_state='matched', project_choices='book,map' WHERE id='t-disc'",
            [],
        )
        .unwrap();
    assert!(relocate("store-a", "/first", "/second"));
    let rematching: bool = store
        .conn
        .query_row(
            "SELECT project_state='pending' AND project_choices IS NULL FROM threads WHERE id='t-disc'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(rematching);
    assert!(!relocate("store-a", "/first", "/second"));
    store
        .conn
        .execute("UPDATE threads SET project_state='chosen' WHERE id='t-disc'", [])
        .unwrap();
    assert!(!relocate("store-a", "/second", "/third"));
    store
        .conn
        .execute("UPDATE threads SET project_state='matched' WHERE id='t-disc'", [])
        .unwrap();
    store
        .import_thread_history("t-disc", &SessionHistory::default(), None, 2)
        .unwrap();
    assert!(!relocate("store-a", "/second", "/third"));
    assert_eq!(store.thread_meta("t-disc").unwrap().unwrap().cwd, "/second");
}

#[test]
fn pending_move_enter_retarget_and_cancel_preserve_and_restore_snapshot() {
    use crowbar_protocol::lever::HarnessKind;

    let store = store_in_temp("pending-move-lifecycle");
    let turn = store
        .begin_turn_with_attachments(
            "t-pm",
            Some(NewThread {
                project: None,
                title: "Pending move",
                cwd: "/tmp/proj",
                harness_instance: "claude-code",
                harness_name: "Claude Code",
                mode: "accept-edits",
            }),
            "turn 1",
            None,
            TurnAttachments::default(),
            10,
        )
        .unwrap();
    store.set_thread_model("t-pm", "claude-opus-4", 11).unwrap();
    store.set_thread_effort("t-pm", Some("high"), 11).unwrap();
    store.set_harness_session_id("t-pm", "ses-a").unwrap();
    store.finish_turn("t-pm", turn, &TurnState::Done, None, 12).unwrap();

    store
        .set_pending_move_target(
            "t-pm",
            &PendingMoveUpdate {
                target_instance: "opencode",
                target_harness_name: "OpenCode",
                target_model: Some("openai/gpt-5"),
                target_mode: "ask-first",
                target_effort: None,
                mode_tightened: true,
                mode_named: false,
                task_handoff: true,
                pre_move_harness_name: Some("Claude Code"),
                pre_move_kind: Some(HarnessKind::ClaudeCode),
                pre_move_accent: Some("#D97757"),
                pre_move_model: Some("claude-opus-4"),
                pre_move_mode: Some("accept-edits"),
                pre_move_effort: Some("high"),
            },
            20,
        )
        .unwrap();

    assert!(store.task_handoff_pending("t-pm").unwrap());
    let meta_b = store.thread_meta("t-pm").unwrap().unwrap();
    assert_eq!(meta_b.harness_instance, "opencode");
    assert_eq!(meta_b.session_instance.as_deref(), Some("claude-code"));
    assert_eq!(meta_b.mode, "ask-first");
    assert_eq!(meta_b.effort, None);
    let snap_b = meta_b.pending_move.as_ref().expect("pending move snapshot");
    assert_eq!(snap_b.from_instance, "claude-code");
    assert_eq!(snap_b.harness_name.as_deref(), Some("Claude Code"));
    assert_eq!(snap_b.kind, Some(HarnessKind::ClaudeCode));
    assert_eq!(snap_b.accent.as_deref(), Some("#D97757"));
    assert_eq!(snap_b.model.as_deref(), Some("claude-opus-4"));
    assert_eq!(snap_b.mode.as_deref(), Some("accept-edits"));
    assert_eq!(snap_b.effort.as_deref(), Some("high"));
    assert!(snap_b.mode_tightened);

    let wire = snap_b.to_wire(PendingMoveTarget {
        instance: "opencode",
        harness_name: "OpenCode",
        kind: Some(HarnessKind::OpenCode),
        accent: Some("#49D7E8"),
        model: meta_b.model.as_deref(),
        mode: &meta_b.mode,
    });
    assert_eq!(wire.from_instance, "claude-code");
    assert_eq!(wire.to_instance, "opencode");
    assert_eq!(wire.mode_changed_to.as_deref(), Some("ask-first"));
    assert_eq!(wire.pre_pending_mode.as_deref(), Some("accept-edits"));

    assert_eq!(
        store
            .thread_by_harness_session("claude-code", "ses-a")
            .unwrap()
            .map(|r| r.0),
        Some("t-pm".to_string())
    );
    assert!(store.thread_by_harness_session("opencode", "ses-a").unwrap().is_none());

    store
        .set_pending_move_target(
            "t-pm",
            &PendingMoveUpdate {
                target_instance: "work-acp",
                target_harness_name: "Work ACP",
                target_model: Some("acp-model"),
                target_mode: "ask-first",
                target_effort: Some("medium"),
                mode_tightened: true,
                mode_named: false,
                task_handoff: false,
                pre_move_harness_name: Some("OpenCode"),
                pre_move_kind: Some(HarnessKind::OpenCode),
                pre_move_accent: Some("#49D7E8"),
                pre_move_model: Some("openai/gpt-5"),
                pre_move_mode: Some("ask-first"),
                pre_move_effort: None,
            },
            30,
        )
        .unwrap();

    let meta_c = store.thread_meta("t-pm").unwrap().unwrap();
    assert_eq!(meta_c.harness_instance, "work-acp");
    assert_eq!(meta_c.session_instance.as_deref(), Some("claude-code"));
    let snap_c = meta_c.pending_move.as_ref().expect("preserved snapshot");
    assert_eq!(snap_c.harness_name.as_deref(), Some("Claude Code"));
    assert_eq!(snap_c.kind, Some(HarnessKind::ClaudeCode));
    assert_eq!(snap_c.model.as_deref(), Some("claude-opus-4"));
    assert_eq!(snap_c.mode.as_deref(), Some("accept-edits"));
    assert_eq!(snap_c.effort.as_deref(), Some("high"));

    store.clear_pending_mode_tightened("t-pm").unwrap();
    assert!(store.task_handoff_pending("t-pm").unwrap());
    let meta_c2 = store.thread_meta("t-pm").unwrap().unwrap();
    let snap_c2 = meta_c2.pending_move.as_ref().unwrap();
    assert!(!snap_c2.mode_tightened);
    assert_eq!(snap_c2.mode.as_deref(), Some("accept-edits"));

    let restored_effort = snap_c2.effort.clone();
    let restored_mode = store
        .cancel_pending_move(
            "t-pm",
            "Claude Code",
            Some("claude-opus-4"),
            None,
            restored_effort.as_deref(),
            40,
        )
        .unwrap();
    assert_eq!(restored_mode, "accept-edits");

    let cancelled = store.thread_meta("t-pm").unwrap().unwrap();
    assert_eq!(cancelled.harness_instance, "claude-code");
    assert_eq!(cancelled.session_instance.as_deref(), Some("claude-code"));
    assert_eq!(cancelled.mode, "accept-edits");
    assert_eq!(cancelled.effort.as_deref(), Some("high"));
    assert_eq!(cancelled.pending_move, None);
    assert!(!store.task_handoff_pending("t-pm").unwrap());
    assert!(store.thread_moves("t-pm").unwrap().is_empty());
}

#[test]
fn atomic_commit_thread_move_handles_shared_non_shared_composed_handoff_and_failure() {
    use crowbar_protocol::lever::HarnessKind;

    let store = store_in_temp("commit-thread-move");
    let turn1 = store
        .begin_turn_with_attachments(
            "t-cm",
            Some(NewThread {
                project: None,
                title: "Commit move",
                cwd: "/tmp/a",
                harness_instance: "claude-a",
                harness_name: "Claude A",
                mode: "ask-first",
            }),
            "hello",
            None,
            TurnAttachments::default(),
            10,
        )
        .unwrap();
    store
        .set_harness_session_id_for_peers("t-cm", "ses-1", &["claude-a"], Some("claude:home:/shared"))
        .unwrap();
    store.finish_turn("t-cm", turn1, &TurnState::Done, None, 11).unwrap();

    let turn2 = store
        .begin_turn_with_attachments("t-cm", None, "second", None, TurnAttachments::default(), 20)
        .unwrap();
    let shared_mv = store
        .commit_thread_move(
            "t-cm",
            &CommitThreadMove {
                new_instance: "claude-b",
                new_harness_name: "Claude B",
                new_continuation_key: Some("claude:home:/shared"),
                new_session_id: "ses-1",
                retire_old_session: None,
                handoff: None,
                move_record: NewThreadMove {
                    turn_number: turn2,
                    from_instance: "claude-a",
                    from_harness_name: "Claude A",
                    from_kind: Some(HarnessKind::ClaudeCode),
                    from_accent: Some("#D97757"),
                    from_model: Some("claude-sonnet-4"),
                    to_instance: "claude-b",
                    to_harness_name: "Claude B",
                    to_kind: Some(HarnessKind::ClaudeCode),
                    to_accent: Some("#E89B73"),
                    to_model: Some("claude-opus-4"),
                    mode_changed_to: None,
                    continued_session: true,
                    failed: false,
                    error: None,
                },
            },
            21,
        )
        .unwrap();
    assert!(shared_mv.continued_session);
    assert!(!shared_mv.failed);
    assert!(store.retired_sessions_for_thread("t-cm").unwrap().is_empty());
    let meta_after_shared = store.thread_meta("t-cm").unwrap().unwrap();
    assert_eq!(meta_after_shared.session_instance.as_deref(), Some("claude-b"));
    assert_eq!(meta_after_shared.harness_session_id.as_deref(), Some("ses-1"));
    assert!(!meta_after_shared.needs_handoff);
    assert_eq!(meta_after_shared.handoff_kind, None);
    store.finish_turn("t-cm", turn2, &TurnState::Done, None, 22).unwrap();

    store
        .move_thread_to_project("t-cm", &prepared("/tmp/b"), true, Some("ses-1"), 25)
        .unwrap();
    let meta_after_proj = store.thread_meta("t-cm").unwrap().unwrap();
    assert!(meta_after_proj.needs_handoff);
    assert_eq!(meta_after_proj.handoff_kind, Some(HandoffKind::Project));

    let turn3 = store
        .begin_turn_with_attachments("t-cm", None, "third", None, TurnAttachments::default(), 30)
        .unwrap();
    let non_shared_mv = store
        .commit_thread_move(
            "t-cm",
            &CommitThreadMove {
                new_instance: "opencode",
                new_harness_name: "OpenCode",
                new_continuation_key: Some("opencode:db:/tmp/oc.db"),
                new_session_id: "ses-oc-3",
                retire_old_session: Some(RetiredSession {
                    instance_id: "claude-b",
                    session_id: "ses-1",
                    continuation_key: Some("claude:home:/shared"),
                }),
                handoff: Some((HandoffKind::Harness, Some("Claude B"))),
                move_record: NewThreadMove {
                    turn_number: turn3,
                    from_instance: "claude-b",
                    from_harness_name: "Claude B",
                    from_kind: Some(HarnessKind::ClaudeCode),
                    from_accent: Some("#E89B73"),
                    from_model: Some("claude-opus-4"),
                    to_instance: "opencode",
                    to_harness_name: "OpenCode",
                    to_kind: Some(HarnessKind::OpenCode),
                    to_accent: Some("#49D7E8"),
                    to_model: Some("openai/gpt-5"),
                    mode_changed_to: Some("ask-first"),
                    continued_session: false,
                    failed: false,
                    error: None,
                },
            },
            31,
        )
        .unwrap();
    assert!(!non_shared_mv.continued_session);
    assert_eq!(non_shared_mv.to_wire().mode_changed_to.as_deref(), Some("ask-first"));

    let meta_after_non_shared = store.thread_meta("t-cm").unwrap().unwrap();
    assert_eq!(meta_after_non_shared.session_instance.as_deref(), Some("opencode"));
    assert_eq!(
        meta_after_non_shared.session_continuation_key.as_deref(),
        Some("opencode:db:/tmp/oc.db")
    );
    assert!(meta_after_non_shared.needs_handoff);
    assert_eq!(meta_after_non_shared.handoff_kind, Some(HandoffKind::ProjectAndHarness));
    assert_eq!(meta_after_non_shared.handoff_from_harness.as_deref(), Some("Claude B"));

    let failed = store
        .mark_thread_move_failed("t-cm", turn3, "handoff refused")
        .unwrap()
        .expect("updated move row");
    assert!(failed.failed);
    assert_eq!(failed.error.as_deref(), Some("handoff refused"));
    assert_eq!(failed.id, non_shared_mv.id);

    let rec = store.get_thread("t-cm").unwrap().unwrap();
    assert_eq!(rec.moves.len(), 2);
    assert_eq!(rec.moves[0].turn, turn2);
    assert_eq!(rec.moves[1].turn, turn3);
    assert!(rec.moves[1].failed);

    store.clear_handoff_needed("t-cm").unwrap();
    let cleared = store.thread_meta("t-cm").unwrap().unwrap();
    assert!(!cleared.needs_handoff);
    assert_eq!(cleared.handoff_kind, None);
    assert_eq!(cleared.handoff_from_harness, None);

    store
        .mark_handoff_needed("t-cm", HandoffKind::Harness, Some("OpenCode"))
        .unwrap();
    store.mark_handoff_needed("t-cm", HandoffKind::Project, None).unwrap();
    let composed = store.thread_meta("t-cm").unwrap().unwrap();
    assert_eq!(composed.handoff_kind, Some(HandoffKind::ProjectAndHarness));
    assert_eq!(composed.handoff_from_harness.as_deref(), Some("OpenCode"));

    store
        .conn
        .execute_batch("CREATE TRIGGER abort_mv BEFORE INSERT ON thread_moves BEGIN SELECT RAISE(ABORT, 'boom'); END;")
        .unwrap();
    let turn4 = store
        .begin_turn_with_attachments("t-cm", None, "fourth", None, TurnAttachments::default(), 40)
        .unwrap();
    let err = store.commit_thread_move(
        "t-cm",
        &CommitThreadMove {
            new_instance: "work-acp",
            new_harness_name: "Work ACP",
            new_continuation_key: Some("acp:instance:work-acp"),
            new_session_id: "ses-acp-4",
            retire_old_session: Some(RetiredSession {
                instance_id: "opencode",
                session_id: "ses-oc-3",
                continuation_key: Some("opencode:db:/tmp/oc.db"),
            }),
            handoff: Some((HandoffKind::Harness, Some("OpenCode"))),
            move_record: NewThreadMove {
                turn_number: turn4,
                from_instance: "opencode",
                from_harness_name: "OpenCode",
                from_kind: Some(HarnessKind::OpenCode),
                from_accent: Some("#49D7E8"),
                from_model: None,
                to_instance: "work-acp",
                to_harness_name: "Work ACP",
                to_kind: Some(HarnessKind::Acp),
                to_accent: None,
                to_model: None,
                mode_changed_to: None,
                continued_session: false,
                failed: false,
                error: None,
            },
        },
        41,
    );
    assert!(err.is_err());
    store.conn.execute_batch("DROP TRIGGER abort_mv").unwrap();
    let rolled_back = store.thread_meta("t-cm").unwrap().unwrap();
    assert_eq!(rolled_back.session_instance.as_deref(), Some("opencode"));
    assert_eq!(rolled_back.harness_session_id.as_deref(), Some("ses-oc-3"));
}

#[test]
fn peer_group_discovery_and_ignored_sessions_survive_source_instance_removal() {
    let store = store_in_temp("peer-group-discovery");
    let shared_ck = "claude:home:/home/p/.claude";

    let t1 = store
        .begin_turn_with_attachments(
            "t-a1",
            Some(NewThread {
                project: None,
                title: "Peer thread",
                cwd: "/tmp",
                harness_instance: "claude-a",
                harness_name: "Claude A",
                mode: "ask-first",
            }),
            "hi",
            None,
            TurnAttachments::default(),
            10,
        )
        .unwrap();
    store
        .set_harness_session_id_for_peers("t-a1", "ses-live", &["claude-a", "claude-a2"], Some(shared_ck))
        .unwrap();
    store
        .upsert_subagent(
            &SubagentPatch {
                origin: crate::store::SubagentOrigin::Launch,
                thread_id: "t-a1",
                turn_number: t1,
                harness_session_id: "ses-sub-a",
                title: Some("Sub A"),
                state: Some(SubagentState::Done),
                error: None,
            },
            11,
        )
        .unwrap();
    store
        .ignore_session_with_key("claude-a", "ses-ret-a", "moved", Some("t-a1"), Some(shared_ck), 12)
        .unwrap();
    store
        .remember_quiet_session("claude-a", "ses-quiet-a", "2026-01-01T00:00:00Z")
        .unwrap();
    store
        .remember_quiet_session("claude-a2", "ses-quiet-a", "2026-02-01T00:00:00Z")
        .unwrap();

    let (owned, ignored) = store
        .known_harness_sessions_for_peers(&["claude-a2"], shared_ck)
        .unwrap();
    assert!(owned.contains("ses-live"));
    assert!(ignored.contains("ses-ret-a"));
    assert!(ignored.contains("ses-sub-a"));

    let found = store
        .thread_by_harness_session_for_peers(&["claude-a2"], shared_ck, "ses-live")
        .unwrap();
    assert_eq!(found.map(|r| r.0), Some("t-a1".to_string()));

    let quiet = store
        .quiet_sessions_for_peers(&["claude-a", "claude-a2"], shared_ck)
        .unwrap();
    assert_eq!(
        quiet.get("ses-quiet-a").map(String::as_str),
        Some("2026-02-01T00:00:00Z")
    );

    let t2 = store
        .begin_turn_with_attachments("t-a1", None, "move away", None, TurnAttachments::default(), 20)
        .unwrap();
    store
        .commit_thread_move(
            "t-a1",
            &CommitThreadMove {
                new_instance: "opencode",
                new_harness_name: "OpenCode",
                new_continuation_key: Some("opencode:db:/tmp/oc.db"),
                new_session_id: "ses-oc",
                retire_old_session: Some(RetiredSession {
                    instance_id: "claude-a",
                    session_id: "ses-live",
                    continuation_key: Some(shared_ck),
                }),
                handoff: Some((HandoffKind::Harness, Some("Claude A"))),
                move_record: NewThreadMove {
                    turn_number: t2,
                    from_instance: "claude-a",
                    from_harness_name: "Claude A",
                    from_kind: None,
                    from_accent: None,
                    from_model: None,
                    to_instance: "opencode",
                    to_harness_name: "OpenCode",
                    to_kind: None,
                    to_accent: None,
                    to_model: None,
                    mode_changed_to: None,
                    continued_session: false,
                    failed: false,
                    error: None,
                },
            },
            21,
        )
        .unwrap();

    let (owned_a2, ignored_a2) = store
        .known_harness_sessions_for_peers(&["claude-a2"], shared_ck)
        .unwrap();
    assert!(!owned_a2.contains("ses-live"));
    assert!(ignored_a2.contains("ses-live"));
    assert!(ignored_a2.contains("ses-sub-a"));
    assert!(ignored_a2.contains("ses-ret-a"));

    let (_, ignored_oc) = store
        .known_harness_sessions_for_peers(&["opencode"], "opencode:db:/tmp/oc.db")
        .unwrap();
    assert!(!ignored_oc.contains("ses-sub-a"));
}

#[test]
fn retired_sessions_span_multiple_instances_and_exclude_live_sibling_ownership() {
    let store = store_in_temp("multi-instance-retired");
    let ck_a = "claude:home:/shared-a";
    let ck_b = "opencode:db:/shared-b";
    let ck_c = "acp:instance:inst-c";

    let t1 = store
        .begin_turn_with_attachments(
            "t-multi",
            Some(NewThread {
                project: None,
                title: "Multi move",
                cwd: "/tmp",
                harness_instance: "inst-a",
                harness_name: "Inst A",
                mode: "ask-first",
            }),
            "m1",
            None,
            TurnAttachments::default(),
            10,
        )
        .unwrap();
    store
        .set_harness_session_id_for_peers("t-multi", "ses-a", &["inst-a"], Some(ck_a))
        .unwrap();
    store.finish_turn("t-multi", t1, &TurnState::Done, None, 11).unwrap();

    let t2 = store
        .begin_turn_with_attachments("t-multi", None, "m2", None, TurnAttachments::default(), 20)
        .unwrap();
    store
        .commit_thread_move(
            "t-multi",
            &CommitThreadMove {
                new_instance: "inst-b",
                new_harness_name: "Inst B",
                new_continuation_key: Some(ck_b),
                new_session_id: "ses-b",
                retire_old_session: Some(RetiredSession {
                    instance_id: "inst-a",
                    session_id: "ses-a",
                    continuation_key: Some(ck_a),
                }),
                handoff: Some((HandoffKind::Harness, Some("Inst A"))),
                move_record: NewThreadMove {
                    turn_number: t2,
                    from_instance: "inst-a",
                    from_harness_name: "Inst A",
                    from_kind: None,
                    from_accent: None,
                    from_model: None,
                    to_instance: "inst-b",
                    to_harness_name: "Inst B",
                    to_kind: None,
                    to_accent: None,
                    to_model: None,
                    mode_changed_to: None,
                    continued_session: false,
                    failed: false,
                    error: None,
                },
            },
            21,
        )
        .unwrap();
    store.finish_turn("t-multi", t2, &TurnState::Done, None, 22).unwrap();

    let t3 = store
        .begin_turn_with_attachments("t-multi", None, "m3", None, TurnAttachments::default(), 30)
        .unwrap();
    store
        .commit_thread_move(
            "t-multi",
            &CommitThreadMove {
                new_instance: "inst-c",
                new_harness_name: "Inst C",
                new_continuation_key: Some(ck_c),
                new_session_id: "ses-c",
                retire_old_session: Some(RetiredSession {
                    instance_id: "inst-b",
                    session_id: "ses-b",
                    continuation_key: Some(ck_b),
                }),
                handoff: Some((HandoffKind::Harness, Some("Inst B"))),
                move_record: NewThreadMove {
                    turn_number: t3,
                    from_instance: "inst-b",
                    from_harness_name: "Inst B",
                    from_kind: None,
                    from_accent: None,
                    from_model: None,
                    to_instance: "inst-c",
                    to_harness_name: "Inst C",
                    to_kind: None,
                    to_accent: None,
                    to_model: None,
                    mode_changed_to: None,
                    continued_session: false,
                    failed: false,
                    error: None,
                },
            },
            31,
        )
        .unwrap();

    assert_eq!(
        store.retired_sessions_for_thread("t-multi").unwrap(),
        vec![
            ("inst-a".to_string(), "ses-a".to_string()),
            ("inst-b".to_string(), "ses-b".to_string()),
        ]
    );

    store
        .begin_turn_with_attachments(
            "t-unrelated",
            Some(NewThread {
                project: None,
                title: "Unrelated",
                cwd: "/tmp",
                harness_instance: "inst-d",
                harness_name: "Inst D",
                mode: "ask-first",
            }),
            "u1",
            None,
            TurnAttachments::default(),
            32,
        )
        .unwrap();
    store
        .set_harness_session_id_for_peers("t-unrelated", "ses-a", &["inst-d"], Some("acp:instance:inst-d"))
        .unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-multi").unwrap(),
        vec![
            ("inst-a".to_string(), "ses-a".to_string()),
            ("inst-b".to_string(), "ses-b".to_string()),
        ]
    );

    store
        .begin_turn_with_attachments(
            "t-sibling",
            Some(NewThread {
                project: None,
                title: "Sibling",
                cwd: "/tmp",
                harness_instance: "inst-a2",
                harness_name: "Inst A2",
                mode: "ask-first",
            }),
            "s1",
            None,
            TurnAttachments::default(),
            35,
        )
        .unwrap();
    store
        .set_harness_session_id_for_peers("t-sibling", "ses-a", &["inst-a2"], Some(ck_a))
        .unwrap();
    assert_eq!(
        store.retired_sessions_for_thread("t-multi").unwrap(),
        vec![("inst-b".to_string(), "ses-b".to_string())]
    );

    store
        .mark_session_deleted_for_instance("t-multi", "inst-b", "ses-b", Some(ck_b), 40)
        .unwrap();
    assert!(store.retired_sessions_for_thread("t-multi").unwrap().is_empty());
    assert_eq!(
        store
            .thread_meta("t-multi")
            .unwrap()
            .unwrap()
            .harness_session_id
            .as_deref(),
        Some("ses-c")
    );
}

#[test]
fn listing_threads_does_not_scan_finished_requests() {
    let store = store_in_temp("list-requests");
    begin_thread(&store, "t-1", "Review");
    let scan_steps = |store: &Store| {
        let mut list = store.prepare_thread_summaries("1").unwrap();
        list.query_one(params![-1, 0], |_| Ok(())).unwrap();
        list.get_status(rusqlite::StatementStatus::FullscanStep)
    };
    let empty = scan_steps(&store);
    store
        .conn
        .execute_batch(
            "INSERT INTO requests (id, thread_id, turn_number, kind, title, answers, state, seq) VALUES
             ('r-1', 't-1', 1, 'question', 'First', '[]', 'answered', 1),
             ('r-2', 't-1', 1, 'question', 'Second', '[]', 'withdrawn', 2),
             ('r-3', 't-1', 1, 'question', 'Third', '[]', 'waiting', 3);",
        )
        .unwrap();
    assert!(summary_of(&store, "t-1").waiting);
    assert_eq!(scan_steps(&store), empty);
    store
        .end_request("r-3", &RequestState::Withdrawn, None, &BTreeMap::new(), 11)
        .unwrap();
    assert!(!summary_of(&store, "t-1").waiting);
    assert_eq!(scan_steps(&store), empty);

    let path = store.path().to_owned();
    store
        .conn
        .execute_batch("UPDATE requests SET state = 'waiting' WHERE id = 'r-3';")
        .unwrap();
    store.close().unwrap();
    let reopened = Store::open(&path, 12).unwrap();
    let thread = reopened.get_thread("t-1").unwrap().unwrap();
    assert_eq!(thread.turns[0].requests.len(), 3);
    assert_eq!(thread.turns[0].requests[2].state, RequestState::Withdrawn);
    assert!(!summary_of(&reopened, "t-1").waiting);
    assert_eq!(scan_steps(&reopened), empty);
}

#[test]
fn agent_history_pages_filter_before_counting_and_leave_the_persons_list_intact() {
    let store = store_in_temp("list-threads-page");
    for (idx, (id, ts, archived)) in [
        ("t-1", 10, false),
        ("t-2", 20, true),
        ("t-3", 30, false),
        ("t-4", 40, false),
    ]
    .into_iter()
    .enumerate()
    {
        store
            .begin_turn(
                id,
                Some(NewThread {
                    project: None,
                    title: &format!("Thread {idx}"),
                    cwd: "/tmp",
                    harness_instance: "opencode",
                    harness_name: "OpenCode",
                    mode: "ask-first",
                }),
                "hi",
                None,
                ts,
            )
            .unwrap();
        if archived {
            store.archive_thread(id, true).unwrap();
        }
    }

    store
        .conn
        .execute_batch(
            "INSERT INTO projects (id, name) VALUES ('p-book','Book');
         UPDATE threads SET project_id='p-book', project_state='matched';",
        )
        .unwrap();
    let (page1, total_active) = store.agent_history_page("t-1", &[], 0, 2).unwrap();
    assert_eq!(total_active, 3);
    assert_eq!(
        page1.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["t-4", "t-3"]
    );

    let (page2, _) = store.agent_history_page("t-1", &[], 2, 2).unwrap();
    assert_eq!(page2.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["t-1"]);

    let (partial, total) = store.agent_history_page("t-1", &["t-3", "t-4"], 0, 2).unwrap();
    assert_eq!(total, 1);
    assert_eq!(partial[0].id, "t-1");
    assert_eq!(store.agent_history_page("t-1", &["t-1"], 0, 2).unwrap().1, 0);
    let all_page = store.list_threads().unwrap();
    assert_eq!(all_page.len(), 4);
    assert_eq!(
        all_page.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["t-4", "t-3", "t-2", "t-1"]
    );
}

#[test]
fn another_version_or_any_change_to_the_schema_names_another_file() {
    let (version, whole) = (schema::SCHEMA_VERSION, schema::SCHEMA);
    let current = schema::file_name(version, whole);
    for previous in [74, 75, 76, 77] {
        assert_ne!(
            current,
            schema::file_name(previous, whole),
            "a single-target reader cannot open team choices"
        );
    }
    for previous in [78, 79, 80] {
        assert_ne!(
            current,
            schema::file_name(previous, whole),
            "A Lever that cannot enforce a saved group pause must never open its queue"
        );
    }
    assert_eq!(database_in(Path::new("/state")), Path::new("/state").join(&current));
    assert_eq!(database_in(Path::new("/state")), database_in(Path::new("/state")));
    let fingerprint = current
        .strip_prefix(&format!("lever-v{version}-"))
        .and_then(|rest| rest.strip_suffix(".sqlite"))
        .unwrap();
    assert!(fingerprint.len() == 8 && fingerprint.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    for other in [version - 1, version + 1] {
        assert_eq!(
            schema::file_name(other, whole),
            format!("lever-v{other}-{fingerprint}.sqlite")
        );
    }
    for (at, _) in whole.match_indices('\n').step_by(20) {
        let (before, after) = whole.split_at(at);
        for changed in [format!("{before} {after}"), format!("{before}{}", &after[1..])] {
            assert_ne!(schema::file_name(version, &changed), current, "at {at}");
        }
    }
}

#[test]
fn a_store_holds_the_schema_and_nothing_else_when_it_is_made_and_when_it_is_opened_again() {
    let schema = |conn: &Connection| -> Vec<(String, Option<String>)> {
        let mut all = conn
            .prepare("SELECT name,sql FROM main.sqlite_master ORDER BY name")
            .unwrap();
        all.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let written = Connection::open_in_memory().unwrap();
    written.execute_batch(schema::SCHEMA).unwrap();
    written.execute_batch(schema::LOOKUPS).unwrap();
    let whole = schema(&written);
    let made = store_in_temp("made");
    assert_eq!(schema(&made.conn), whole);
    begin_thread(&made, "book", "Chapter");
    let path = made.path().to_owned();
    made.close().unwrap();
    let store = Store::open(&path, 2).unwrap();
    assert_eq!(schema(&store.conn), whole);
    assert_eq!(store.list_threads().unwrap().len(), 1);

    let empty = path.with_file_name("empty.sqlite");
    std::fs::write(&empty, "").unwrap();
    let without_tables = path.with_file_name("without-tables.sqlite");
    Connection::open(&without_tables)
        .unwrap()
        .execute_batch("PRAGMA journal_mode = WAL")
        .unwrap();
    assert!(std::fs::metadata(&without_tables).unwrap().len() > 0);
    for path in [empty, without_tables] {
        assert_eq!(
            schema(&Store::open(&path, 1).unwrap().conn),
            whole,
            "{}",
            path.display()
        );
    }
}

#[test]
fn a_file_sqlite_cannot_read_is_refused_and_keeps_its_bytes() {
    let store = store_in_temp("unreadable");
    let path = store.path().with_file_name("notes.sqlite");
    let bytes = "These are notes. ".repeat(400);
    std::fs::write(&path, &bytes).unwrap();
    let error = Store::open(&path, 1).err().expect("the file is not a database");
    assert!(error.contains(path.to_str().unwrap()), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), bytes.as_bytes());
}

#[test]
fn reopening_twice_changes_no_finished_task_or_turn() {
    let store = store_in_temp("finished-tasks");
    let db = store.path().to_owned();
    let turn = begin_thread(&store, "parent", "Question");
    store.append_answer("parent", turn, "Original answer", 13).unwrap();
    store.finish_turn("parent", turn, &TurnState::Done, None, 14).unwrap();
    assert_eq!(store.task_parent("parent").unwrap(), None);
    assert!(store.task_history("parent", None).unwrap().tasks.is_empty());
    store
        .conn
        .execute_batch(
            "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
         VALUES ('group','folder','parent',1,'key','hash',21);
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,error)
         VALUES ('task','high',0,1,0,'group',0,'second','two','/tmp','read-only+never','commands','refused',21,22,'Unavailable');",
        )
        .unwrap();
    store.close().unwrap();
    for time in [30, 40] {
        let store = Store::open(&db, time).unwrap();
        assert_eq!(
            store.get_thread("parent").unwrap().unwrap().turns[0].answer,
            "Original answer"
        );
        assert_eq!(store.task_parent("parent").unwrap(), None);
        let row: (String, String) = store.conn.query_row(
            "SELECT g.delivery,t.state FROM task_groups g JOIN tasks t ON t.group_id=g.id WHERE g.parent_thread='parent'",
            [], |r| Ok((r.get(0)?,r.get(1)?))
        ).unwrap();
        assert_eq!(row, ("manual".into(), "refused".into()));
        store.close().unwrap();
    }
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn a_refused_assignment_rolls_back_its_group_child_and_first_turn() {
    let store = store_in_temp("assignment");
    begin_thread(&store, "parent", "Review");
    let result = store.all_or_none("give a task", || {
        store
            .conn
            .execute_batch(
                "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
             VALUES ('group','folder','parent',1,'key','hash',11);
             INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('child','opencode','OpenCode','ask-first','Check','/tmp',11,11);",
            )
            .unwrap();
        store.create_turn("child", "Check", None, 11)?;
        store.conn.execute_batch(
            "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
             VALUES ('task','high',0,1,0,'group',0,'second','two','/tmp','read-only+never','commands','starting',11,'child',1);
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
             VALUES ('other','high',0,1,0,'group',0,'third','three','/tmp','read-only+never','commands','refused',11,11);"
        ).map_err(|e| e.to_string())
    });
    assert!(
        result
            .unwrap_err()
            .contains("UNIQUE constraint failed: tasks.group_id, tasks.position")
    );
    assert!(store.thread_meta("child").unwrap().is_none());
    for table in ["task_groups", "tasks"] {
        assert_eq!(
            store
                .conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        store
            .conn
            .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let dir = store.path().parent().unwrap().to_owned();
    store.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn task_recovery_uses_the_assigned_turn_and_holds_unsent_returns_once() {
    let store = store_in_temp("task-recovery");
    let path = store.path().to_owned();
    for id in [
        "parent",
        "done",
        "failed",
        "stopped",
        "running",
        "worker",
        "question",
        "removed",
        "again",
        "lost-helper",
        "lost-turn",
    ] {
        begin_thread(&store, id, "Review");
        if id != "running" {
            let state = match id {
                "failed" => TurnState::Failed,
                "stopped" => TurnState::Stopped,
                _ => TurnState::Done,
            };
            store
                .finish_turn(id, 1, &state, Some("Private child detail"), 15)
                .unwrap();
        }
    }
    store.create_turn("done", "Follow up", None, 16).unwrap();
    store.finish_turn("done", 2, &TurnState::Failed, None, 19).unwrap();
    for id in ["again", "lost-turn", "done"] {
        store.create_turn(id, "", Some(TurnOrigin::Harness), 16).unwrap();
    }
    store
        .finish_turn("lost-turn", 2, &TurnState::Interrupted, None, 18)
        .unwrap();
    store.conn.execute_batch(
        "INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
           VALUES ('helper','opencode','worker',1,'session','Check','working',12,1),
                  ('lost','opencode','lost-helper',1,'lost-session','Check','interrupted',12,2);
         INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq)
           VALUES ('ask','question',1,'command','Check','[]','waiting',1),
                  ('continued','again',2,'question','Which part?','[]','waiting',2),
                  ('later','done',2,'command','Check','[]','waiting',2),
                  ('unrelated','done',3,'question','Which part?','[]','waiting',3);
         INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,return_turn,created_at) VALUES
           ('first','folder','parent',1,'a','hash','collecting',NULL,10),
           ('second','folder','parent',1,'b','hash','manual',NULL,10),
           ('third','folder','parent',1,'c','hash','suppressed',NULL,10),
           ('fourth','folder','parent',1,'d','hash','ready',NULL,10),
           ('fifth','folder','parent',1,'e','hash','delivered',1,10),
           ('sixth','folder','parent',1,'f','hash','collecting',NULL,10);
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn) VALUES
           ('done','high',0,1,0,'first',0,'one','example','/tmp','read-only','commands','working',10,NULL,'done',1),
           ('failed','high',0,1,0,'first',1,'one','example','/tmp','read-only','commands','starting',10,NULL,'failed',1),
           ('stopped','high',0,1,0,'first',2,'one','example','/tmp','read-only','commands','working',10,NULL,'stopped',1),
           ('running','high',0,1,0,'second',0,'one','example','/tmp','read-only','commands','starting',10,NULL,'running',1),
           ('worker','high',0,1,0,'second',1,'one','example','/tmp','read-only','commands','working',10,NULL,'worker',1),
           ('question','high',0,1,0,'second',2,'one','example','/tmp','read-only','commands','working',10,NULL,'question',1),
           ('removed','high',0,1,0,'third',0,'one','example','/tmp','read-only','commands','working',10,NULL,'removed',1),
           ('again','high',0,1,0,'third',1,'one','example','/tmp','read-only','commands','working',10,NULL,'again',1),
           ('lost-helper','high',0,1,0,'sixth',0,'one','example','/tmp','read-only','commands','working',10,NULL,'lost-helper',1),
           ('lost-turn','high',0,1,0,'sixth',1,'one','example','/tmp','read-only','commands','working',10,NULL,'lost-turn',1),
           ('saved','high',0,1,0,'fourth',0,'one','example','/tmp','read-only','commands','done',10,18,NULL,NULL),
           ('refusal','high',0,1,0,'fifth',0,'one','example','/tmp','read-only','commands','refused',10,11,NULL,NULL);
         DELETE FROM threads WHERE id='removed';"
    ).unwrap();
    for task in store.task_history("parent", None).unwrap().tasks {
        assert_eq!(
            task.waiting,
            matches!(task.id.as_str(), "question" | "again"),
            "{}",
            task.id
        );
    }
    store.conn.execute_batch(
        "CREATE TRIGGER refuse_hold BEFORE UPDATE OF delivery ON task_groups BEGIN SELECT RAISE(ABORT,'full'); END;"
    ).unwrap();
    store.close().unwrap();
    assert!(Store::open(&path, 25).is_err());
    let db = rusqlite::Connection::open(&path).unwrap();
    let pending: i64 = db
        .query_row("SELECT count(*) FROM tasks WHERE ended_at IS NULL", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(pending, 10);
    db.execute_batch("DROP TRIGGER refuse_hold").unwrap();
    drop(db);
    for now in [30, 40] {
        let store = Store::open(&path, now).unwrap();
        let history = store.task_history("parent", None).unwrap();
        assert_eq!(history.tasks.len(), 12);
        for task in history.tasks {
            let (state, ended) = match task.id.as_str() {
                "done" | "failed" | "stopped" => (task.id.as_str(), 15),
                "saved" => ("done", 18),
                "refusal" => ("refused", 11),
                _ => ("interrupted", 30),
            };
            assert_eq!(task.state.as_str(), state, "{}", task.id);
            assert_eq!(task.ended, Some(ended), "{}", task.id);
            if matches!(state, "failed" | "interrupted") && task.child.is_some() {
                let reason = task.error.as_deref().unwrap();
                assert!(reason.contains("child thread"));
                assert!(!reason.contains("Private"));
            } else {
                assert!(task.error.is_none());
            }
        }
        let mut statement = store
            .conn
            .prepare("SELECT delivery FROM task_groups ORDER BY seq")
            .unwrap();
        let delivery = statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(delivery, ["held", "manual", "suppressed", "held", "delivered", "held"]);
        drop(statement);
        assert_eq!(store.get_thread("parent").unwrap().unwrap().turns.len(), 1);
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_suppressed_return_is_not_a_group_stop() {
    let store = store_in_temp("suppressed-group");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Review");
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
           VALUES ('group','folder','parent',1,'key','hash','suppressed',10);
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
           VALUES ('checked','high',0,1,0,'group',0,'one','example','/tmp','read-only','commands','done',10,11);",
        )
        .unwrap();
    store.close().unwrap();
    for now in [20, 30] {
        let store = Store::open(&path, now).unwrap();
        let tasks = store.task_history("parent", None).unwrap().tasks;
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].state.as_str(), "done");
        assert!(!tasks[0].group_stopped && !tasks[0].return_pending);
        assert!(store.group_to_stop("parent", "group", true).unwrap().is_none());
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn task_recovery_keeps_saved_stops_without_changing_a_finished_sibling() {
    let store = store_in_temp("stop");
    let path = store.path().to_owned();
    for id in ["parent", "one", "two"] {
        begin_thread(&store, id, "Review");
        store.finish_turn(id, 1, &TurnState::Done, None, 15).unwrap();
    }
    store.conn.execute_batch(
        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
           VALUES ('group','folder','parent',1,'key','hash','collecting',10);
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
           VALUES ('checked','high',0,1,0,'group',0,'one','example','/tmp','read-only','commands','done',10,15,'one',1),
                  ('stopping','high',0,1,0,'group',1,'two','example','/tmp','read-only','commands','working',10,NULL,'two',1);"
    ).unwrap();
    store.stop_tasks(Some("parent"), None, None).unwrap();
    store.close().unwrap();
    for now in [30, 40] {
        let store = Store::open(&path, now).unwrap();
        let tasks = store.task_history("parent", None).unwrap().tasks;
        assert_eq!(tasks[0].state.as_str(), "done");
        assert_eq!(tasks[1].state.as_str(), "stopped");
        assert_eq!(tasks[1].ended, Some(30));
        assert_eq!(
            store
                .conn
                .query_row("SELECT delivery FROM task_groups", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "suppressed"
        );
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn parent_with_confirmed_access(store: &Store) -> u64 {
    let turn = store
        .begin_turn(
            "parent",
            Some(NewThread {
                project: None,
                title: "Parent",
                cwd: "/tmp",
                harness_instance: "codex",
                harness_name: "Codex",
                mode: "read-only",
            }),
            "Check",
            None,
            10,
        )
        .unwrap();
    store
        .set_effective_access(
            "parent",
            Some(turn),
            ("read-only", None),
            "workspace-write",
            "/tmp",
            Some("session"),
        )
        .unwrap();
    turn
}

#[test]
fn access_confirmed_for_no_session_is_confirmed_again() {
    let store = store_in_temp("unbound-access");
    let path = store.path().to_owned();
    parent_with_confirmed_access(&store);
    store.set_harness_session_id("parent", "session").unwrap();
    assert!(store.access_config("parent").unwrap().is_some());
    for thread in ["moving", "ordinary"] {
        let turn = begin_thread(&store, thread, "Move");
        store.finish_turn(thread, turn, &TurnState::Done, None, 11).unwrap();
    }
    store
        .conn
        .execute_batch(
            "UPDATE threads SET harness_instance='other' WHERE id IN ('moving','ordinary');
             INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
             VALUES ('ready','folder','moving',1,'key','hash','ready',12);
             UPDATE threads SET pending_task_move=1 WHERE id='moving';
             UPDATE threads SET access_session_id=NULL;",
        )
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 20).unwrap();
    assert!(store.access_config("parent").unwrap().is_none());
    assert!(store.session_access("parent", true).unwrap().is_none());
    assert!(store.task_handoff_pending("moving").unwrap());
    assert!(!store.task_handoff_pending("ordinary").unwrap());
    assert!(!store.task_handoff_pending("parent").unwrap());
    store
        .cancel_pending_move("moving", "Claude Code", None, None, None, 21)
        .unwrap();
    assert!(!store.task_handoff_pending("moving").unwrap());
    store
        .set_effective_access(
            "parent",
            None,
            ("read-only", None),
            "workspace-write",
            "/tmp",
            Some("session"),
        )
        .unwrap();
    assert!(store.access_config("parent").unwrap().is_some());
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn an_access_confirmation_belongs_to_one_session_even_on_the_same_instance() {
    let store = store_in_temp("session-access");
    parent_with_confirmed_access(&store);
    store.set_harness_session_id("parent", "session").unwrap();
    assert!(store.access_config("parent").unwrap().is_some());
    store.set_harness_session_id("parent", "another").unwrap();
    assert!(store.access_config("parent").unwrap().is_none());
    store.set_harness_session_id("parent", "session").unwrap();
    assert!(store.access_config("parent").unwrap().is_none());
}

#[test]
fn pending_move_cancellation_only_restores_the_original_access_confirmation() {
    let store = store_in_temp("cancel-access");
    let turn = parent_with_confirmed_access(&store);
    store.set_harness_session_id("parent", "session").unwrap();
    store.finish_turn("parent", turn, &TurnState::Done, None, 11).unwrap();
    let target = PendingMoveUpdate {
        target_instance: "opencode",
        target_harness_name: "OpenCode",
        target_model: None,
        target_mode: "ask-first",
        target_effort: None,
        mode_tightened: true,
        mode_named: false,
        task_handoff: false,
        pre_move_harness_name: Some("Codex"),
        pre_move_kind: Some(crowbar_protocol::lever::HarnessKind::Codex),
        pre_move_accent: None,
        pre_move_model: None,
        pre_move_mode: Some("read-only"),
        pre_move_effort: None,
    };
    for mode in [None, Some("unrestricted")] {
        store.set_pending_move_target("parent", &target, 12).unwrap();
        let restored = store
            .cancel_pending_move("parent", "Codex", None, mode, None, 13)
            .unwrap();
        assert_eq!(restored, mode.unwrap_or("read-only"));
        assert_eq!(store.access_config("parent").unwrap().is_some(), mode.is_none());
    }
}

#[test]
fn switching_instances_before_a_session_opens_drops_the_previous_access_confirmation() {
    let store = store_in_temp("retarget-access");
    let turn = parent_with_confirmed_access(&store);
    store
        .finish_turn("parent", turn, &TurnState::Failed, Some("No session"), 11)
        .unwrap();
    store
        .set_thread_target_same_session(
            "parent",
            &SameSessionTarget {
                harness_instance: Some("other"),
                harness_name: Some("Other"),
                model: None,
                mode: Some("unrestricted"),
                mode_named: false,
                effort: None,
            },
            12,
        )
        .unwrap();
    assert_eq!(store.access_config("parent").unwrap(), None);
}

#[test]
fn cancelling_after_the_target_reports_access_does_not_transfer_its_confirmation() {
    let store = store_in_temp("move-confirmation");
    let turn = parent_with_confirmed_access(&store);
    store.set_harness_session_id("parent", "first").unwrap();
    store.finish_turn("parent", turn, &TurnState::Done, None, 11).unwrap();
    store
        .set_pending_move_target(
            "parent",
            &PendingMoveUpdate {
                target_instance: "other",
                target_harness_name: "Other",
                target_model: None,
                target_mode: "read-only+never",
                target_effort: None,
                mode_tightened: false,
                mode_named: false,
                task_handoff: false,
                pre_move_harness_name: Some("Codex"),
                pre_move_kind: Some(crowbar_protocol::lever::HarnessKind::Codex),
                pre_move_accent: None,
                pre_move_model: None,
                pre_move_mode: Some("read-only"),
                pre_move_effort: None,
            },
            12,
        )
        .unwrap();
    assert_eq!(store.access_config("parent").unwrap(), None);
    let next = store.begin_turn("parent", None, "Check", None, 13).unwrap();
    store
        .set_effective_access(
            "parent",
            Some(next),
            ("read-only+never", None),
            "unrestricted",
            "/tmp",
            Some("second"),
        )
        .unwrap();
    assert_eq!(store.access_config("parent").unwrap(), None);
    store
        .finish_turn("parent", next, &TurnState::Interrupted, None, 14)
        .unwrap();
    store
        .cancel_pending_move("parent", "Codex", None, None, None, 15)
        .unwrap();
    assert_eq!(store.access_config("parent").unwrap(), None);
}

fn three_assignments_with_queued_questions() -> Store {
    let store = store_in_temp("cancel-assignment");
    for id in ["parent", "one", "two", "three"] {
        begin_thread(&store, id, "Read");
    }
    store
        .conn
        .execute_batch(
            "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
           VALUES ('group','folder','parent',1,'key','hash','collecting',10);
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
           VALUES ('first','high',0,1,0,'group',0,'one','example','/tmp','read-only','commands','working',10,'one',1),
                  ('second','high',0,1,0,'group',1,'two','example','/tmp','read-only','commands','working',10,'two',1),
                  ('third','high',0,1,0,'group',2,'three','example','/tmp','read-only','commands','working',10,'three',1);
         INSERT INTO queued(id,thread_id,turn_number,text,state,created_at)
           SELECT id,child_thread,child_turn,'A later question','queued',11 FROM tasks;",
        )
        .unwrap();
    store
}

#[test]
fn a_suppressed_report_keeps_stop_for_an_attached_pending_return() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store.conn.execute_batch(
        "UPDATE task_groups SET delivery='suppressed',report_only_stop=1;
         INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at,within_task)
           VALUES ('nested','folder','one',1,'next','hash','collecting',11,'first');
         UPDATE tasks SET state='done',ended_at=12;
         UPDATE tasks SET group_id='nested' WHERE id='second';",
    ).unwrap();
    let can_stop = || {
        let allowed = store.group_to_stop("parent", "group", true).unwrap().is_some();
        let rows = store.group_tasks("parent", "group").unwrap();
        let earlier = store.earlier_tasks("parent", 2, None).unwrap();
        for input_changed in [false, true] {
            let refreshed = store.assignments_for_child("one", input_changed).unwrap();
            assert_eq!(refreshed.len(), rows.len());
            assert!(refreshed.iter().all(|(_, row)| row.can_stop_group() == allowed));
        }
        assert_eq!(rows.iter().any(TaskSummary::can_stop_group), allowed);
        assert_eq!(earlier.iter().any(TaskSummary::can_stop_group), allowed);
        allowed
    };
    for delivery in ["collecting", "ready", "held", "suppressed"] {
        store
            .conn
            .execute("UPDATE task_groups SET delivery=?1 WHERE id='nested'", [delivery])
            .unwrap();
        assert_eq!(can_stop(), delivery != "suppressed", "{delivery}");
    }
    store
        .conn
        .execute_batch("UPDATE task_groups SET delivery='held' WHERE id='nested';")
        .unwrap();
    assert!(can_stop());
    let check_scope = |attached| {
        assert_eq!(store.group_stop_includes_group("group", "nested").unwrap(), attached);
        assert_eq!(
            store.thread_stop_includes_group("parent", None, "nested").unwrap(),
            attached
        );
        assert_eq!(
            store.thread_stop_includes_group("parent", Some(1), "nested").unwrap(),
            attached
        );
        assert!(!store.thread_stop_includes_group("parent", Some(2), "nested").unwrap());
        assert!(!store.thread_stop_includes_group("three", Some(1), "nested").unwrap());
        assert!(store.thread_stop_includes_group("one", Some(1), "nested").unwrap());
        assert!(!store.group_stop_includes_group("nested", "group").unwrap());
    };
    check_scope(true);
    store.conn.execute_batch(
        "INSERT INTO promotions (child_thread,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn,folder_id)
         SELECT child_thread,'parent',1,group_id,id,instance,model,effort,cwd,access,limited_to,child_turn,'folder' FROM tasks WHERE id='first';",
    ).unwrap();
    assert!(!can_stop());
    check_scope(false);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_calling_turn_controls_whether_a_wait_can_use_the_clock() {
    let store = three_assignments_with_queued_questions();
    let clock = WaitRecord {
        id: "later".into(),
        thread_id: "one".into(),
        kind: "time".into(),
        spec: "{}".into(),
        what: "Read again".into(),
        repeat: false,
        held: None,
        held_at: None,
        lifted_at: None,
        next_at: Some(100),
        pending: None,
        fired: Vec::new(),
        turns: 0,
        created_at: 11,
    };
    let refused = |turn| {
        for repeat in [true, false] {
            let wait = WaitRecord {
                repeat,
                ..clock.clone()
            };
            assert_eq!(
                store.insert_wait_on(&wait, Some(turn), &[]).unwrap_err(),
                "Delegates cannot schedule future turns. They can wait for events."
            );
            assert!(store.wait(&wait.id).unwrap().is_none());
        }
    };
    assert!(store.insert_wait_on(&clock, Some(99), &[]).is_err());
    refused(1);
    store.insert_planned_wait(&clock, Some(1), &[], true).unwrap();
    assert_eq!(
        store.scheduled_retry("one", WaitLift::Message).unwrap().as_ref(),
        Some(&clock)
    );
    assert!(store.delete_wait(&clock.id).unwrap());
    let event = WaitRecord {
        id: "event".into(),
        kind: "notification_arrived".into(),
        repeat: true,
        next_at: None,
        pending: Some("{}".into()),
        ..clock.clone()
    };
    store.insert_wait_on(&event, Some(1), &[]).unwrap();
    store
        .conn
        .execute("DELETE FROM queued WHERE thread_id='one'", [])
        .unwrap();
    store.finish_turn("one", 1, &TurnState::Done, None, 12).unwrap();
    let wake = store.begin_wait_turn(&event, "Notification arrived", 13).unwrap();
    assert_eq!(store.input_assignment("one", wake).unwrap(), Some(1));
    assert_eq!(store.wait(&event.id).unwrap().unwrap().turns, 1);
    refused(wake);
    store.finish_turn("one", wake, &TurnState::Done, None, 14).unwrap();
    let report = store
        .begin_harness_turn_from(
            "one",
            "",
            HarnessTurnContext {
                source: Some(TurnContextSource::Report(wake)),
                ..Default::default()
            },
            14,
        )
        .unwrap();
    assert_eq!(store.input_assignment("one", report).unwrap(), Some(1));
    refused(report);
    store.finish_turn("one", report, &TurnState::Done, None, 14).unwrap();
    let personal = store
        .begin_turn_with_attachments(
            "one",
            None,
            "Read again",
            None,
            TurnAttachments {
                from_person: true,
                ..Default::default()
            },
            15,
        )
        .unwrap();
    store.insert_wait_on(&clock, Some(personal), &[]).unwrap();
    store.set_wait_pending(&clock.id, Some("{}")).unwrap();
    assert_eq!(store.parked_assignment("one", None, Some(&clock.id)).unwrap(), None);
    store.finish_turn("one", personal, &TurnState::Done, None, 16).unwrap();
    let next = store
        .create_turn("one", "Check", Some(TurnOrigin::Assignment), 17)
        .unwrap();
    store
        .conn
        .execute_batch(&format!(
            "UPDATE tasks SET state='done',ended_at=16 WHERE id='first';
             UPDATE tasks SET child_thread='one',child_turn={next} WHERE id='second';"
        ))
        .unwrap();
    store.finish_turn("one", next, &TurnState::Done, None, 18).unwrap();
    let callback = store.begin_harness_turn("one", "Check", 19).unwrap();
    store.finish_turn("one", callback, &TurnState::Done, None, 20).unwrap();
    let answer = store.begin_private_input_turn("one", callback, "Answer", 21).unwrap();
    assert!(store.delete_wait(&event.id).unwrap());
    assert_eq!(store.input_assignment("one", callback).unwrap(), Some(next));
    assert_eq!(store.input_assignment("one", answer).unwrap(), Some(next));
    store.finish_turn("one", answer, &TurnState::Done, None, 22).unwrap();
    let unbound = store
        .begin_harness_turn_from("one", "Check", Default::default(), 23)
        .unwrap();
    for unknown in [callback, answer, unbound] {
        assert!(store.check_time_wait("one", unknown).is_err());
        assert!(store.insert_wait_on(&event, Some(unknown), &[]).is_err());
    }
    store.insert_wait_on(&event, Some(report), &[]).unwrap();
    assert_eq!(store.parked_assignment("one", None, Some(&event.id)).unwrap(), Some(1));
    discard(store);
}

#[test]
fn a_session_callback_cannot_claim_the_origin_of_a_verified_personal_report() {
    use TurnContextSource::{Report, Scheduled, Session};

    let store = three_assignments_with_queued_questions();
    store.finish_turn("one", 1, &TurnState::Done, None, 12).unwrap();
    let personal = store.begin_turn("one", None, "Check the wording", None, 13).unwrap();
    store.finish_turn("one", personal, &TurnState::Done, None, 14).unwrap();
    let reply = store.begin_turn("one", None, "Use the draft", None, 15).unwrap();
    store.bind_input_turn("one", reply, 1).unwrap();
    store.finish_turn("one", reply, &TurnState::Done, None, 16).unwrap();
    let private_input = |source| {
        let turn = store
            .begin_private_input_turn("one", source, "Private input", 16)
            .unwrap();
        store.finish_turn("one", turn, &TurnState::Done, None, 17).unwrap();
        turn
    };
    let assigned_input = private_input(reply);
    let personal_input = private_input(personal);
    let callback = store.begin_harness_turn("one", "", 17).unwrap();
    store.finish_turn("one", callback, &TurnState::Done, None, 17).unwrap();
    let answer = private_input(callback);
    for turn in [callback, answer] {
        assert!(store.check_time_wait("one", turn).is_err());
    }
    let resumed = store.begin_turn("one", None, "Continue", None, 17).unwrap();
    store
        .conn
        .execute_batch(&format!(
            "UPDATE turns SET continues=1 WHERE thread_id='one' AND turn_number={resumed};
         UPDATE tasks SET child_turn={resumed} WHERE id='first';"
        ))
        .unwrap();
    store.finish_turn("one", resumed, &TurnState::Done, None, 18).unwrap();
    let check = |source, allowed| {
        let context = HarnessTurnContext {
            source: Some(source),
            ..Default::default()
        };
        let turn = store.begin_harness_turn_from("one", "", context, 19).unwrap();
        store.bind_turn_reference("one", turn, &format!("turn-{turn}")).unwrap();
        assert_eq!(store.check_time_wait("one", turn).is_ok(), allowed);
        store.finish_turn("one", turn, &TurnState::Done, None, 20).unwrap();
        turn
    };
    let report = check(Report(personal), true);
    check(Report(report), true);
    check(Report(callback), false);
    check(Report(answer), false);
    check(Session(personal), false);
    check(Session(report), false);
    check(Report(personal_input), true);
    check(Session(personal_input), false);
    let job = check(Scheduled, true);
    check(Report(job), true);
    check(Session(job), false);
    for assigned in [1, reply, assigned_input, resumed] {
        let report = check(Report(assigned), false);
        assert_eq!(store.input_assignment("one", report).unwrap(), Some(resumed));
    }
    discard(store);
}

#[test]
fn finishing_or_continuing_an_assignment_keeps_its_turns_distinct_from_a_promotion() {
    let store = three_assignments_with_queued_questions();
    store.finish_turn("one", 1, &TurnState::Done, None, 12).unwrap();
    let unbound = store
        .begin_harness_turn_from("one", "Read", Default::default(), 12)
        .unwrap();
    assert!(store.check_time_wait("one", unbound).is_err());
    store.finish_turn("one", unbound, &TurnState::Done, None, 12).unwrap();
    let report = store
        .create_turn("one", "Report", Some(TurnOrigin::TaskResult), 13)
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE turns SET continues=1 WHERE thread_id='one' AND turn_number=?1",
            [report as i64],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE tasks SET child_turn=?1,state='done',ended_at=14 WHERE id='first'",
            [report as i64],
        )
        .unwrap();
    store.finish_turn("one", report, &TurnState::Done, None, 14).unwrap();
    let native = store.begin_harness_turn("one", "Read", 15).unwrap();
    for turn in [1, report, native] {
        assert!(store.check_time_wait("one", turn).is_err());
    }
    store.conn.execute_batch(
        "INSERT INTO promotions (child_thread,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn,folder_id)
         SELECT child_thread,'parent',1,group_id,id,instance,model,effort,cwd,access,limited_to,child_turn,'folder' FROM tasks WHERE id='first';",
    ).unwrap();
    store.check_time_wait("one", native).unwrap();
    discard(store);
}

#[test]
fn group_stop_holds_a_wait_before_its_cancelled_assignment_settles() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store
        .conn
        .execute_batch(
            "INSERT INTO waits (id,thread_id,kind,spec,what,created_at)
           VALUES ('later','one','notification_arrived','{}','Read again',11);
         INSERT INTO meta(key,value) VALUES ('wait_source:later','first');",
        )
        .unwrap();
    store.finish_turn("one", 1, &TurnState::Done, None, 12).unwrap();
    store
        .cancel_task(&crowbar_protocol::lever::TaskChild {
            thread: "one".into(),
            turn: 1,
        })
        .unwrap();
    store
        .begin_turn_with_attachments(
            "one",
            None,
            "Another question.",
            None,
            super::TurnAttachments {
                from_person: true,
                ..Default::default()
            },
            13,
        )
        .unwrap();
    store.lift_waits("one", 13).unwrap();
    assert!(store.is_assigned_turn("one", 1).unwrap());
    let stop = store.group_to_stop("parent", "group", true).unwrap().unwrap();
    store.stop_group(&stop, 14).unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 15).unwrap();
    assert_eq!(store.wait("later").unwrap().unwrap().held.as_deref(), Some("stop"));
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_personal_turn_stopping_at_restart_does_not_release_a_cancelled_assignments_wait() {
    for stopping in [true, false] {
        let store = three_assignments_with_queued_questions();
        let path = store.path().to_owned();
        store
            .conn
            .execute_batch(
                "DELETE FROM queued WHERE thread_id='one';
             INSERT INTO waits (id,thread_id,kind,spec,what,created_at)
             VALUES ('later','one','notification_arrived','{}','Check the draft',11);
             INSERT INTO meta(key,value) VALUES ('wait_source:later','first');",
            )
            .unwrap();
        store.finish_turn("one", 1, &TurnState::Done, None, 12).unwrap();
        let turn = store.begin_turn("one", None, "Read again", None, 13).unwrap();
        store
            .cancel_task(&crowbar_protocol::lever::TaskChild {
                thread: "one".into(),
                turn: 1,
            })
            .unwrap();
        if stopping {
            store.mark_turn_stopping("one", turn).unwrap();
        }
        store.close().unwrap();
        for now in [14, 15] {
            let store = Store::open(&path, now).unwrap();
            let retained: bool = store
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM meta WHERE key='wait_source:later' AND value='first')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(retained, stopping);
            store.close().unwrap();
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

fn defer_steer(store: &Store, turn: u64) {
    store
        .conn
        .execute(
            "INSERT INTO queued(id,thread_id,turn_number,text,state,from_person,created_at)
             VALUES ('steer','one',?1,'Read again','steering',1,11)",
            [turn as i64],
        )
        .unwrap();
    store
        .accept_queued_steer(
            "steer",
            NewSteer {
                thread_id: "one",
                turn_number: turn,
                text: "Read again",
                shares: None,
                images: None,
                documents: None,
                now: 11,
            },
            SteerAcceptance::AfterTurn,
        )
        .unwrap();
}

#[test]
fn a_suppressed_outer_group_can_revoke_only_its_attached_deferred_hold() {
    for promoted in [false, true] {
        let store = three_assignments_with_queued_questions();
        store.finish_turn("one", 1, &TurnState::Done, None, 12).unwrap();
        store
            .conn
            .execute_batch(
                "DELETE FROM queued;
             UPDATE task_groups SET delivery='suppressed',report_only_stop=1;
             INSERT INTO task_groups(id,folder_id,parent_thread,parent_turn,caller_key,request_hash,
                                     delivery,created_at,within_task,report_only_stop)
             VALUES ('nested','folder','two',1,'next','hash','suppressed',11,'second',1);
             UPDATE tasks SET state='done',ended_at=12;
             UPDATE tasks SET group_id='nested' WHERE id='first';
             INSERT INTO waits(id,thread_id,kind,spec,what,held,held_at,created_at)
             VALUES ('owned','one','notification_arrived','{}','Read again','stop',12,12),
                    ('independent','one','time','{}','Another chapter','stop',12,12);
             INSERT INTO meta(key,value) VALUES ('wait_source:owned','first');",
            )
            .unwrap();
        let turn = store.begin_turn("one", None, "Read", None, 13).unwrap();
        let check_rows = |expected: bool| {
            let rows = store.group_tasks("parent", "group").unwrap();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|task| task.can_stop_group() == expected));
            let earlier = store.earlier_tasks("parent", 2, None).unwrap();
            assert_eq!(earlier.iter().any(TaskSummary::can_stop_group), expected);
        };
        assert!(store.group_to_stop("parent", "group", true).unwrap().is_none());
        check_rows(false);
        defer_steer(&store, turn);
        assert!(store.group_to_stop("parent", "group", false).unwrap().is_none());
        check_rows(true);
        if promoted {
            store.conn.execute_batch(
                "INSERT INTO promotions(child_thread,parent_thread,parent_turn,group_id,task_id,instance,model,
                                        effort,cwd,access,limited_to,child_turn,folder_id)
                 SELECT child_thread,'parent',1,group_id,id,instance,model,effort,cwd,access,limited_to,child_turn,'folder'
                 FROM tasks WHERE id='second';"
            ).unwrap();
            assert!(store.group_to_stop("parent", "group", true).unwrap().is_none());
        } else {
            let stop = store.group_to_stop("parent", "group", true).unwrap().unwrap();
            store.stop_group(&stop, 14).unwrap();
        }
        check_rows(false);
        store.finish_turn("one", turn, &TurnState::Done, None, 15).unwrap();
        let lifted = store.lift_selected_waits("one", 16, WaitLift::DeferredSteer).unwrap();
        assert!(lifted.iter().any(|w| w.id == "independent"));
        assert_eq!(lifted.iter().any(|w| w.id == "owned"), promoted);
        discard(store);
    }
}

#[test]
fn stopping_an_attached_thread_revokes_its_older_groups_deferred_hold() {
    let store = three_assignments_with_queued_questions();
    store.finish_turn("one", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute_batch(
            "DELETE FROM queued;
         INSERT INTO task_groups(id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
         VALUES ('older','folder','two',1,'next','hash','suppressed',11);
         UPDATE tasks SET group_id='older',state='done',ended_at=12 WHERE id='first';
         INSERT INTO waits(id,thread_id,kind,spec,what,held,held_at,created_at)
         VALUES ('owned','one','notification_arrived','{}','Read again','moved',12,12);
         INSERT INTO meta(key,value) VALUES ('wait_source:owned','first');",
        )
        .unwrap();
    let turn = store.begin_turn("one", None, "Read", None, 13).unwrap();
    defer_steer(&store, turn);
    let stop = store.group_to_stop("parent", "group", true).unwrap().unwrap();
    assert!(stop.whole_threads().any(|child| child == "one"));
    store.stop_group(&stop, 14).unwrap();
    store.finish_turn("one", turn, &TurnState::Done, None, 15).unwrap();
    assert!(store.settled_steers().unwrap().is_empty());
    assert!(
        store
            .lift_selected_waits("one", 16, WaitLift::DeferredSteer)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.wait("owned").unwrap().unwrap().held.as_deref(), Some("moved"));
    discard(store);
}

#[test]
fn stopping_an_input_turn_supersedes_its_deferred_steer() {
    for group in [true, false] {
        let store = three_assignments_with_queued_questions();
        store.finish_turn("one", 1, &TurnState::Done, None, 11).unwrap();
        store
            .conn
            .execute_batch(
                "DELETE FROM queued WHERE thread_id='one';
                 UPDATE tasks SET state='done',ended_at=11 WHERE id='first';",
            )
            .unwrap();
        let turn = store.begin_turn("one", None, "The reply", None, 11).unwrap();
        store.conn.execute_batch(
            "UPDATE turns SET origin='harness',from_person=0 WHERE thread_id='one' AND turn_number=2;
             INSERT INTO task_input_turns(turn,task) SELECT id,'first' FROM turns WHERE thread_id='one' AND turn_number=2;"
        ).unwrap();
        defer_steer(&store, turn);
        let inputs = store.input_turns_for_stop("parent", 1).unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!((inputs[0].thread.as_str(), inputs[0].turn), ("one", 2));
        assert!(
            !store
                .attached_children("parent", Some(1))
                .unwrap()
                .contains(&inputs[0].thread)
        );
        if group {
            let stop = store.group_to_stop("parent", "group", true).unwrap().unwrap();
            assert_eq!(stop.input_turns, inputs);
            store.stop_group(&stop, 12).unwrap();
        } else {
            store
                .stop_tasks_and_inputs(Some("parent"), Some(1), None, &inputs)
                .unwrap();
        }
        store.finish_turn("one", turn, &TurnState::Done, None, 13).unwrap();
        assert!(store.settled_steers().unwrap().is_empty());
        assert!(
            !store
                .conn
                .prepare("SELECT 1 FROM meta WHERE key GLOB 'personal_steer:*'")
                .unwrap()
                .exists([])
                .unwrap()
        );
        discard(store);
    }
}

#[test]
fn an_interrupted_steer_cannot_lift_a_new_hold_or_a_replacement_wait() {
    let store = store_in_temp("steer-holds");
    let path = store.path().to_owned();
    let turn = begin_thread(&store, "one", "Read");
    store
        .conn
        .execute_batch(
            "WITH ids(id) AS (VALUES ('original'),('held-again'),('replacement'))
             INSERT INTO waits(id,thread_id,kind,spec,what,held,held_at,created_at)
             SELECT id,'one','time','{}','Read again','stop',11,11 FROM ids;",
        )
        .unwrap();
    defer_steer(&store, turn);
    store.hold_wait("held-again", "stop", 11).unwrap();
    store.delete_wait("replacement").unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO waits(id,thread_id,kind,spec,what,held,held_at,created_at)
             VALUES ('replacement','one','time','{}','Read again','stop',11,11);",
        )
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 12).unwrap();
    assert_eq!(store.turn_state("one", turn).unwrap(), Some(TurnState::Interrupted));
    assert_eq!(store.settled_steers().unwrap(), ["one"]);
    let lifted = store.lift_selected_waits("one", 13, WaitLift::DeferredSteer).unwrap();
    assert_eq!(lifted.len(), 1);
    assert_eq!(lifted[0].id, "original");
    assert!(store.settled_steers().unwrap().is_empty());
    assert_eq!(store.lift_waits("one", 14).unwrap().len(), 2);
    discard(store);
}

#[test]
fn a_persons_message_releases_only_the_stopped_assignments_usable_waits() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store.conn.execute_batch(
        "WITH reasons(held) AS (VALUES (NULL),('moved'),('too-often'),('stop'),('passed'),('goal-note'))
         INSERT INTO waits (id,thread_id,kind,spec,what,held,created_at)
         SELECT id||coalesce(held,'later'), child_thread, 'notification_arrived','{}','Read again',held,11
         FROM tasks CROSS JOIN reasons;
         INSERT INTO meta(key,value) SELECT 'wait_source:'||w.id,t.id FROM waits w JOIN tasks t ON t.child_thread=w.thread_id;",
    ).unwrap();
    store
        .cancel_task(&crowbar_protocol::lever::TaskChild {
            thread: "one".into(),
            turn: 1,
        })
        .unwrap();
    store.finish_turn("one", 1, &TurnState::Stopped, None, 12).unwrap();
    store.finish_task("one", 1, 12).unwrap();
    for thread in ["one", "two"] {
        assert_eq!(store.lift_waits(thread, 13).unwrap().len(), 3);
        for wait in store.waits(Some(thread)).unwrap() {
            store.set_wait_pending(&wait.id, Some("{}")).unwrap();
            let assignment = store.parked_assignment(thread, None, Some(&wait.id)).unwrap();
            if wait.held.is_none() {
                assert_eq!(assignment, (thread == "two").then_some(1), "{}", wait.id);
            } else {
                let retained: bool = store
                    .conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM meta WHERE key='wait_source:'||?1)",
                        [&wait.id],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert!(retained, "{}", wait.id);
            }
        }
    }
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn queued_assignment_answer() -> Store {
    let store = three_assignments_with_queued_questions();
    store.bind_input_turn("one", 1, 1).unwrap();
    store
        .conn
        .execute_batch(
            "DELETE FROM queued WHERE id='first';
         INSERT INTO queued(id,thread_id,turn_number,text,state,created_at,return_from)
         VALUES ('first','one',1,'Answer','queued',11,1);",
        )
        .unwrap();
    store
}

#[test]
fn agent_cancellation_keeps_the_queued_answer_across_restart_and_a_repeated_person_stop() {
    let store = queued_assignment_answer();
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 12).unwrap();
    assert!(store.queue_needs_recovery("one").unwrap());
    assert!(!store.queue_needs_recovery("two").unwrap());
    assert_eq!(store.parked_assignment("one", Some("first"), None).unwrap(), Some(1));
    for by_person in [false, true] {
        let stop = store.group_to_stop("parent", "group", by_person).unwrap().unwrap();
        store.stop_group(&stop, 13).unwrap();
        assert_eq!(store.queued_of("one", true).unwrap()[0].1.state.as_str(), "queued");
        assert!(store.take_stopped_group_inputs().unwrap().queues.is_empty());
    }
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    assert_eq!(store.queued_of("one", true).unwrap()[0].1.state.as_str(), "queued");
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn group_stop_survives_a_restart_before_the_child_is_notified() {
    use crowbar_protocol::lever::QueuedState;

    let store = queued_assignment_answer();
    let path = store.path().to_owned();
    store
        .conn
        .execute_batch(
            "INSERT INTO waits (id,thread_id,kind,spec,what,pending,created_at)
           VALUES ('later','two','notification_arrived','{}','Check again','{}',11),
                  ('personal','two','time','{}','Read the chapter','{}',11);
         INSERT INTO meta(key,value) SELECT 'wait_source:later',task FROM open_assignment_turns
           WHERE thread_id='two' AND turn_number=1;
         INSERT INTO root_asks (id,thread_id,turn_number,request,title,created_at)
           VALUES ('ask','three',1,'{}','Check',11);",
        )
        .unwrap();
    assert_eq!(store.parked_assignment("one", Some("first"), None).unwrap(), Some(1));
    let stop = store.group_to_stop("parent", "group", true).unwrap().unwrap();
    assert_eq!(stop.children.len(), 3);
    store.stop_group(&stop, 13).unwrap();
    assert!(
        !store
            .set_queued_state("one", "first", &QueuedState::Queued, &QueuedState::Going)
            .unwrap()
    );
    store
        .conn
        .execute_batch(
            "INSERT INTO queued(id,thread_id,turn_number,text,state,created_at)
         VALUES ('next','one',1,'After Stop','queued',14);
         CREATE TEMP TRIGGER skip_drop BEFORE UPDATE OF state ON main.queued
         WHEN NEW.state='dropped' BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    assert!(store.drop_stopped_group_queue("one").is_err());
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    let messages = store.queued_of("one", true).unwrap();
    assert_eq!(messages[0].1.state, QueuedState::Dropped);
    assert_eq!(messages[1].1.state, QueuedState::Queued);
    assert_eq!(store.wait("later").unwrap().unwrap().held.as_deref(), Some("stop"));
    assert!(store.wait("personal").unwrap().unwrap().held.is_none());
    assert!(store.root_asks().unwrap().is_empty());
    assert!(
        store
            .group_tasks("parent", "group")
            .unwrap()
            .iter()
            .all(|task| task.group_stopped && task.state.as_str() == "stopped")
    );
    assert_eq!(store.parked_assignment("one", Some("first"), None).unwrap(), None);
    assert_eq!(store.parked_assignment("two", None, Some("later")).unwrap(), None);
    assert!(!store.queue_needs_recovery("one").unwrap());
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_restart_keeps_group_stops_and_queue_boundaries_and_holds_unproven_prompts() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store.close().unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "UPDATE turns SET assignment_start=NULL;
         UPDATE task_groups SET delivery='suppressed',stopped=1 WHERE id='group';
         INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,stopped,created_at)
           VALUES ('cancelled','folder','parent',1,'cancel','hash','suppressed',1,11),
                  ('lost','folder','parent',1,'lost','hash','held',0,12);
         UPDATE tasks SET stop_scope='task',stop_queue_through=(SELECT max(seq) FROM queued) WHERE id='first';
         UPDATE tasks SET group_id='cancelled',position=0,stop_scope='task' WHERE id='second';
         UPDATE tasks SET group_id='lost',position=0,state='interrupted',ended_at=14 WHERE id='third';
         UPDATE turns SET origin='assignment',mode='read-only',state='interrupted',ended_at=14 WHERE thread_id='three';
         INSERT INTO queued (id,thread_id,turn_number,text,state,created_at)
           SELECT child_thread,child_thread,child_turn,'After Stop','queued',15 FROM tasks WHERE stop_scope='task';",
    )
    .unwrap();
    drop(db);
    for now in [30, 40] {
        let store = Store::open(&path, now).unwrap();
        for (id, group, state) in [("one", "group", "dropped"), ("two", "cancelled", "queued")] {
            let stop = store.group_to_stop("parent", group, true).unwrap().unwrap();
            assert!(store.stop_group(&stop, now).unwrap().is_empty());
            let saved = store.group_tasks("parent", group).unwrap();
            assert!(saved[0].group_stopped);
            assert!(!saved[0].return_pending);
            assert_eq!(saved[0].state.as_str(), "stopped");
            let queue = store.queued_of(id, true).unwrap();
            assert_eq!(queue.len(), 2);
            assert_eq!(queue[0].1.state.as_str(), state);
            assert_eq!(queue[1].1.state.as_str(), "queued");
        }
        let cutoffs: (Option<i64>,Option<i64>) = store.conn.query_row(
            "SELECT a.stop_queue_through,b.stop_queue_through FROM tasks a, tasks b WHERE a.id='first' AND b.id='second'",
            [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(cutoffs, (Some(3), None));
        let lost = store.group_tasks("parent", "lost").unwrap();
        assert_eq!(
            lost[0].recovery.unwrap().state,
            crowbar_protocol::lever::RecoveryState::Uncertain
        );
        assert!(!lost[0].group_stopped);
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_saved_delegate_cancellation_keeps_the_queue_unless_the_person_also_stops_the_thread() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    for id in ["one", "two", "three"] {
        if id == "two" {
            store.stop_tasks(Some(id), None, None).unwrap();
        }
        store
            .cancel_task(&crowbar_protocol::lever::TaskChild {
                thread: id.into(),
                turn: 1,
            })
            .unwrap();
        if id == "three" {
            store.stop_tasks(Some(id), None, None).unwrap();
        }
    }
    store.close().unwrap();
    for now in [30, 40] {
        let store = Store::open(&path, now).unwrap();
        let tasks = store.task_history("parent", None).unwrap().tasks;
        assert_eq!(tasks.len(), 3);
        assert!(
            tasks
                .iter()
                .all(|t| t.state.as_str() == "stopped" && t.ended == Some(30))
        );
        for (id, state) in [("one", "queued"), ("two", "dropped"), ("three", "dropped")] {
            let actual: String = store
                .conn
                .query_row("SELECT state FROM queued WHERE thread_id=?1", [id], |r| r.get(0))
                .unwrap();
            assert_eq!(actual, state, "{id}");
        }
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_thread_stop_on_either_side_of_group_stop_still_drops_the_whole_queue() {
    let store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store.stop_tasks(Some("two"), None, None).unwrap();
    store.conn.execute("UPDATE queued SET state='steering'", []).unwrap();
    let group = store.group_to_stop("parent", "group", true).unwrap().unwrap();
    store.stop_group(&group, 11).unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO queued(id,thread_id,turn_number,text,state,created_at)
         SELECT child_thread,child_thread,child_turn,'After Stop','queued',11 FROM tasks",
        )
        .unwrap();
    store.stop_tasks(Some("three"), None, None).unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 30).unwrap();
    for (id, later) in [("one", "queued"), ("two", "dropped"), ("three", "dropped")] {
        let messages = store.queued_of(id, true).unwrap();
        assert_eq!(messages.len(), 2, "{id}");
        assert_eq!(messages[0].1.state.as_str(), "dropped", "{id}");
        assert_eq!(messages[1].1.state.as_str(), later, "{id}");
    }
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn an_interrupted_group_keeps_its_ordered_receipt_and_never_starts_a_return_on_recovery() {
    let store = store_in_temp("group-recovery");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check a change");
    store.finish_turn("parent", 1, &TurnState::Done, None, 11).unwrap();
    let mut request = DelegateGroup {
        team: None,
        team_offer: None,
        roles: Vec::new(),
        goal: None,
        inherited_goal: false,
        allow_unreviewed: None,
        fleet: None,
        messages: false,
        earlier_turns: false,
        alternatives: false,
        history: None,
        report: crowbar_protocol::lever::TaskReport::Each,
        thread: "parent".into(),
        turn: 1,
        key: "check".into(),
        purpose: None,
        assignments: ["one", "two", "three"]
            .into_iter()
            .map(|instance| crowbar_protocol::lever::Assignment {
                replaces_task: None,
                role: None,
                access: Some(crowbar_protocol::lever::DelegateAccess::FilesOnly),
                purpose: None,
                continue_child: None,
                context: None,
                files: Vec::new(),
                instance: instance.into(),
                model: "selected".into(),
                effort: "high".into(),
                brief: format!("Read {instance}"),
                done_when: None,
                stop_when: None,
                deadline: None,
                after: Vec::new(),
                workspace: None,
            })
            .collect(),
        replaces: Vec::new(),
        replacements: Default::default(),
        retries: Default::default(),
        unapproved: Default::default(),
        reassigned_limits: Default::default(),
        evidence: None,
        reviewed_target: None,
        message_choice: None,
    };
    let launch = |name: &str| DelegatePlan::Limited {
        tools: crate::store::DelegateTools::None,
        why: None,
        access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
        session_id: None,
        continuation_key: None,
        child: name.into(),
        name: name.into(),
    };
    let refused = DelegatePlan::Refused {
        access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
        system_copy: false,
        chosen_mode: None,
        reason: "Unavailable".into(),
    };
    let plans = [launch("one"), refused, launch("three")];
    let folder = crate::store::CheckedFolder {
        cwd: "/tmp".into(),
        identity: "1:2".into(),
    };
    let (receipt, tasks) = store
        .begin_group(&request, &folder, &plans, admission(true, 12))
        .unwrap();
    assert_eq!(tasks.len(), 3);
    assert_eq!(
        store.limited_session("one", "one").unwrap().unwrap().access,
        crowbar_protocol::lever::DelegateAccess::FilesOnly
    );
    assert_eq!(
        store
            .conn
            .query_row("SELECT request_hash FROM task_groups", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "7e4ac5905cc54c2a266186c4b4755d2ae64d8c00a1123a1c9a71e6b692c62914"
    );
    store.conn.execute("UPDATE task_groups SET report='group'", []).unwrap();
    store.finish_turn("three", 1, &TurnState::Done, None, 13).unwrap();
    assert!(
        store
            .finish_task("three", 1, 13)
            .unwrap()
            .finished()
            .unwrap()
            .ready
            .is_none()
    );
    store.close().unwrap();
    let first = TaskResultPage {
        task: tasks[0].id.clone(),
        offset: 0,
    };
    for now in [14, 15] {
        let store = Store::open(&path, now).unwrap();
        assert_eq!(
            store.limited_session("one", "one").unwrap().unwrap().access,
            crowbar_protocol::lever::DelegateAccess::FilesOnly
        );
        assert_eq!(store.prior_group(&request).unwrap().unwrap(), (receipt.clone(), true));
        assert!(
            store
                .task_result("parent", &first, &[])
                .unwrap()
                .unwrap()
                .conditions
                .is_none()
        );
        assert!(store.task_parent("one").unwrap().unwrap().access.limited());
        request.assignments.swap(0, 2);
        assert!(!store.prior_group(&request).unwrap().unwrap().1);
        request.assignments.swap(0, 2);
        let after = store.task_history("parent", None).unwrap().tasks;
        assert_eq!(
            after.iter().map(|task| task.state.as_str()).collect::<Vec<_>>(),
            ["interrupted", "refused", "done"]
        );
        for (i, task) in after.iter().enumerate() {
            assert_eq!(task.id, tasks[i].id);
            assert_eq!(task.child, tasks[i].child);
            assert!(task.access.limited());
        }
        assert!(store.active_delegates("parent").unwrap().is_empty());
        assert_eq!(
            store
                .conn
                .query_row("SELECT delivery FROM task_groups", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "held"
        );
        assert_eq!(store.get_thread("parent").unwrap().unwrap().turns.len(), 1);
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn private_tool_details_are_visible_for_confirmation_but_absent_from_the_record() {
    let store = store_in_temp("spelling");
    let thread = "thread";
    let turn = begin_thread(&store, thread, "Dictionary");
    let detail = Some(r#"{"word":"Northwind"}"#);
    let (_, sub) = store
        .upsert_subagent(
            &SubagentPatch {
                origin: crate::store::SubagentOrigin::Launch,
                thread_id: thread,
                turn_number: turn,
                harness_session_id: "child",
                title: None,
                state: Some(SubagentState::Working),
                error: None,
            },
            11,
        )
        .unwrap();
    for title in [
        "spelling_add",
        "crowbar_spelling_remove",
        "Worker mcp__crowbar__spelling_add",
        "generate_image",
        "Run crowbar_generate_image",
        "Worker mcp__crowbar__generate_image",
        "Run generate_image",
        "crowbar_keep_note",
        "Worker mcp__crowbar__find_notes",
        "read_personal_skill",
        "crowbar_read_personal_skill",
        "Worker mcp__crowbar__read_personal_skill",
    ] {
        for new in [true, false] {
            let name = new.then_some(title);
            let (_, act) = store
                .upsert_act(
                    &ActPatch {
                        thread_id: thread,
                        turn_number: turn,
                        harness_call_id: title,
                        is_new: new,
                        kind: Some("other"),
                        title: name,
                        state: None,
                        detail,
                        replace_detail: false,
                    },
                    12,
                )
                .unwrap();
            assert!(act.detail.is_none());
            let child = store
                .upsert_subagent_act(
                    &SubagentActPatch {
                        thread_id: thread,
                        subagent_id: &sub.id,
                        harness_call_id: title,
                        kind: Some("other"),
                        title: name,
                        state: None,
                        detail,
                        replace_detail: false,
                    },
                    13,
                )
                .unwrap();
            assert!(child.detail.is_none());
        }
        let card = store
            .insert_request(
                &NewRequest {
                    thread_id: thread,
                    turn_number: turn,
                    act: None,
                    subagent: None,
                    kind: "other",
                    title,
                    detail,
                    path: None,
                    answers: &[],
                    questions: &[],
                },
                14,
            )
            .unwrap();
        assert_eq!(card.detail.as_deref(), detail);
        assert!(
            store.get_thread(thread).unwrap().unwrap().turns[0]
                .requests
                .iter()
                .all(|r| r.detail.is_none())
        );
        let (_, _, answered) = store
            .end_request(&card.id, &RequestState::Answered, Some("once"), &BTreeMap::new(), 15)
            .unwrap()
            .unwrap();
        assert!(answered.detail.is_none());
    }
    let record = store.get_thread(thread).unwrap().unwrap();
    assert!(!format!("{record:?}").contains("Northwind"));
}

#[test]
fn only_queued_messages_that_need_a_live_caller_are_withdrawn_on_recovery() {
    let store = store_in_temp("queue-authority");
    let path = store.path().to_path_buf();
    begin_thread(&store, "book", "Chapter");
    store
        .conn
        .execute_batch(
            "INSERT INTO queued (id,thread_id,turn_number,text,state,created_at,from_person)
         VALUES ('person','book',1,'Earlier','queued',10,1), ('ordinary','book',1,'Ordinary','steering',11,0);",
        )
        .unwrap();
    drop(store);
    let store = Store::open(&path, 12).unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO queued (id,thread_id,turn_number,text,state,created_at,requires_caller) VALUES
         ('sent','book',1,'Check','queued',12,1), ('steer','book',1,'Steer','steering',13,1),
         ('maybe','book',1,'Uncertain','confirming',14,1);",
        )
        .unwrap();
    drop(store);
    for now in [15, 16] {
        let store = Store::open(&path, now).unwrap();
        for (id, expected) in [
            ("person", "queued"),
            ("ordinary", "uncertain"),
            ("sent", "dropped"),
            ("steer", "uncertain"),
            ("maybe", "uncertain"),
        ] {
            let state: String = store
                .conn
                .query_row("SELECT state FROM queued WHERE id=?1", [id], |r| r.get(0))
                .unwrap();
            assert_eq!(state, expected, "{id}");
        }
    }
}

#[test]
fn review_results_omit_task_previews() {
    let store = store_in_temp("review-previews");
    store
        .conn
        .execute_batch(
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES
               ('parent','opencode','OpenCode','ask-first','Parent','/tmp',1,1),
               ('child','opencode','OpenCode','ask-first','Child','/tmp',2,2);
             INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at) VALUES
               ('parent',1,'Ask','Waiting','done',1,2);",
        )
        .unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at) VALUES
               ('child',1,'Brief','Finished finding','working',20,NULL);
             INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at,folder_id) VALUES
               ('g-1','parent',1,'k-1','h-1',20,'folder-1');
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn) VALUES
               ('task-1','high',0,1,0,'g-1',0,'codex','gpt','/tmp','read-only','commands','working',20,'child',1);",
        )
        .unwrap();
    store
        .append_thought("child", 1, Some("th-key"), "SECRET CHILD THOUGHT", 20)
        .unwrap();
    let (cmp, changed) = store
        .upsert_compaction(
            "parent",
            1,
            Some("cmp-1"),
            &crowbar_protocol::lever::CompactionState::Completed,
            20,
        )
        .unwrap();
    assert!(changed);
    assert_eq!(cmp.state, crowbar_protocol::lever::CompactionState::Completed);

    let progress = store.task_progress("parent", "/tmp").unwrap();
    assert_eq!(progress.len(), 1);
    assert!(progress[0].result.task.activity.is_none());
    assert!(progress[0].result.task.excerpt.is_none());
    let raw = serde_json::to_string(&progress[0]).unwrap();
    assert!(!raw.contains("SECRET CHILD THOUGHT"), "{raw}");
    assert_eq!(raw.matches("\"activity\"").count(), 1, "{raw}");

    store
        .conn
        .execute(
            "UPDATE turns SET state='done', ended_at=25 WHERE thread_id='child' AND turn_number=1",
            [],
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE tasks SET state='done', ended_at=25 WHERE id='task-1'", [])
        .unwrap();
    let result = store
        .task_result(
            "parent",
            &TaskResultPage {
                task: "task-1".into(),
                offset: 0,
            },
            &[],
        )
        .unwrap()
        .unwrap();
    assert!(result.task.activity.is_none());
    assert!(result.task.excerpt.is_none());
    assert_eq!(result.answer.as_deref(), Some("Finished finding"));
}

#[test]
fn timeline_items_share_monotonic_seq_and_record_agent_answer_offsets() {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-lever-store-seq-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(&dir.join("lever.db"), 10).unwrap();
    let tid = "t-timeline-seq";
    store
        .create_thread(
            tid,
            &NewThread {
                project: None,
                title: "Timeline order",
                cwd: "/tmp",
                harness_instance: "codex",
                harness_name: "Codex",
                mode: "workspace",
            },
            10,
        )
        .unwrap();
    let turn = store.create_turn(tid, "Check it", None, 10).unwrap();

    let (_, act1) = store
        .upsert_act(
            &ActPatch {
                thread_id: tid,
                turn_number: turn,
                harness_call_id: "c-1",
                is_new: true,
                kind: Some("command"),
                title: Some("First command"),
                state: Some(&crowbar_protocol::lever::ActState::Done),
                detail: None,
                replace_detail: false,
            },
            11,
        )
        .unwrap();
    let (_, th_at, th_seq, _) = store
        .append_thought(tid, turn, Some("th-1"), "Reasoning after act1", 12)
        .unwrap();
    let (_, act2) = store
        .upsert_act(
            &ActPatch {
                thread_id: tid,
                turn_number: turn,
                harness_call_id: "c-2",
                is_new: true,
                kind: Some("command"),
                title: Some("Second command"),
                state: Some(&crowbar_protocol::lever::ActState::Done),
                detail: None,
                replace_detail: false,
            },
            13,
        )
        .unwrap();

    store.append_answer(tid, turn, "Midway prose.", 14).unwrap();
    let prose_len = "Midway prose.".len() as u64;

    let (_, sub) = store
        .upsert_subagent(
            &SubagentPatch {
                origin: crate::store::SubagentOrigin::Launch,
                thread_id: tid,
                turn_number: turn,
                harness_session_id: "hs-1",
                title: Some("Explorer"),
                state: Some(crowbar_protocol::lever::SubagentState::Done),
                error: None,
            },
            15,
        )
        .unwrap();
    let (cmp, _) = store
        .upsert_compaction(
            tid,
            turn,
            Some("cmp-1"),
            &crowbar_protocol::lever::CompactionState::Completed,
            16,
        )
        .unwrap();
    let steer_seq = store
        .insert_steer(super::NewSteer {
            thread_id: tid,
            turn_number: turn,
            text: "Check docs too",
            shares: None,
            images: None,
            documents: None,
            now: 17,
        })
        .unwrap();

    assert_eq!(act1.at, Some(0));
    assert_eq!(th_at, 0);
    assert_eq!(act2.at, Some(0));
    assert_eq!(sub.at, Some(prose_len));
    assert_eq!(cmp.at, prose_len);
    let seqs = [
        act1.seq,
        Some(th_seq),
        act2.seq,
        sub.seq,
        Some(cmp.seq),
        Some(steer_seq),
    ];
    assert!(seqs.is_sorted_by(|a, b| a < b), "{seqs:?}");

    let loaded = store.get_thread(tid).unwrap().unwrap();
    let t = &loaded.turns[0];
    assert_eq!(t.acts[0].seq, act1.seq);
    assert_eq!(t.thoughts[0].seq, th_seq);
    assert_eq!(t.acts[1].seq, act2.seq);
    assert_eq!(t.subagents[0].at, Some(prose_len));
    assert_eq!(t.subagents[0].seq, sub.seq);
    assert_eq!(t.compactions[0].seq, cmp.seq);
    assert_eq!(t.steered[0].seq, steer_seq);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_imported_subagent_can_have_no_place_and_results_omit_at_and_order() {
    let store = store_in_temp("results-without-place");
    store
        .conn
        .execute_batch(
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES
               ('parent','opencode','OpenCode','ask-first','Parent','/tmp',1,1),
               ('child','opencode','OpenCode','ask-first','Child','/tmp',2,2);
             INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at) VALUES
               ('parent',1,'Ask','Waiting','done',1,2),
               ('child',1,'Brief','Finished finding','working',20,NULL);
             INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq) VALUES
               ('sub-1','opencode','parent',1,'hs-1','Helper','done',10,1);
             INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at,folder_id) VALUES
               ('g-1','parent',1,'k-1','h-1',20,'folder-1');
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn) VALUES
               ('task-1','high',12,7,0,'g-1',0,'codex','gpt','/tmp','read-only','commands','working',20,'child',1);",
        )
        .unwrap();

    let parent = store.get_thread("parent").unwrap().unwrap();
    assert_eq!(parent.turns[0].subagents.len(), 1);
    assert_eq!(parent.turns[0].subagents[0].at, None);
    assert_eq!(parent.turns[0].subagents[0].seq, Some(1));
    assert_eq!(parent.turns[0].tasks.len(), 1);
    assert_eq!(parent.turns[0].tasks[0].at, Some(12));
    assert_eq!(parent.turns[0].tasks[0].seq, Some(7));

    let progress = store.task_progress("parent", "/tmp").unwrap();
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0].result.task.at, None);
    assert_eq!(progress[0].result.task.seq, None);
    let raw_progress = serde_json::to_string(&progress[0]).unwrap();
    assert!(!raw_progress.contains("\"at\":"), "{raw_progress}");
    assert!(!raw_progress.contains("\"order\":"), "{raw_progress}");

    store
        .conn
        .execute(
            "UPDATE turns SET state='done', ended_at=30 WHERE thread_id='child' AND turn_number=1",
            [],
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE tasks SET state='done', ended_at=30 WHERE id='task-1'", [])
        .unwrap();
    let result = store
        .task_result(
            "parent",
            &TaskResultPage {
                task: "task-1".into(),
                offset: 0,
            },
            &[],
        )
        .unwrap()
        .unwrap();
    assert_eq!(result.task.at, None);
    assert_eq!(result.task.seq, None);
    let raw_result = serde_json::to_string(&result).unwrap();
    assert!(!raw_result.contains("\"at\":"), "{raw_result}");
    assert!(!raw_result.contains("\"order\":"), "{raw_result}");
}

#[test]
fn a_turn_stop_covers_only_the_working_turn_that_was_chosen() {
    for loss in ["restart", "shutdown", "harness"] {
        let mut store = store_in_temp("turn-stop");
        let path = store.path().to_owned();
        begin_thread(&store, "book", "Chapter");
        for state in [TurnState::Done, TurnState::Failed] {
            let turn = store.latest_turn("book").unwrap().unwrap().0;
            store.mark_turn_stopping("book", turn).unwrap();
            store.finish_turn("book", turn, &state, None, 12).unwrap();
            store.mark_turn_stopping("book", turn).unwrap();
            store.create_turn("book", "", Some(TurnOrigin::Harness), 13).unwrap();
        }
        store.mark_turn_stopping("book", 3).unwrap();
        store.finish_turn("book", 3, &TurnState::Done, None, 14).unwrap();
        assert!(store.reopen_harness_turn("book", 3, 15).unwrap());
        let prompt = store.create_turn("book", "Check", None, 16).unwrap();
        store.mark_turn_stopping("book", prompt).unwrap();
        store.mark_turn_stopping("book", prompt).unwrap();
        store.create_turn("book", "", Some(TurnOrigin::Harness), 17).unwrap();
        begin_thread(&store, "other", "Elsewhere");
        store.mark_turn_stopping("other", 1).unwrap();
        match loss {
            "restart" => {
                store.close().unwrap();
                store = Store::open(&path, 20).unwrap();
            }
            "shutdown" => {
                store.interrupt_all_working(20).unwrap();
            }
            _ => {
                let ended = store.interrupt_thread_working("book", 20).unwrap();
                assert_eq!(
                    ended.turns,
                    [
                        (3, TurnState::Interrupted),
                        (4, TurnState::Stopped),
                        (5, TurnState::Interrupted)
                    ]
                );
                assert_eq!(store.turn_state("other", 1).unwrap(), Some(TurnState::Working));
                store.interrupt_thread_working("other", 20).unwrap();
            }
        }
        for now in [30, 40] {
            let book = store.get_thread("book").unwrap().unwrap();
            let states: Vec<_> = book.turns.iter().map(|turn| turn.state.as_str()).collect();
            assert_eq!(
                states,
                ["done", "failed", "interrupted", "stopped", "interrupted"],
                "{loss}"
            );
            assert_eq!(store.turn_state("other", 1).unwrap(), Some(TurnState::Stopped));
            let marks: i64 = store
                .conn
                .query_row("SELECT count(*) FROM meta WHERE key GLOB 'stopping_turn:*'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(marks, 0, "{loss}");
            store.close().unwrap();
            store = Store::open(&path, now).unwrap();
        }
        discard(store);
    }
}

#[test]
fn a_turn_stop_recovers_its_assignment_without_stopping_other_input() {
    let mut store = three_assignments_with_queued_questions();
    let path = store.path().to_owned();
    store.mark_turn_stopping("one", 1).unwrap();
    store.mark_turn_stopping("two", 1).unwrap();
    store.stop_tasks(Some("two"), None, None).unwrap();
    store.mark_turn_stopping("three", 2).unwrap();
    for now in [30, 40] {
        store.close().unwrap();
        store = Store::open(&path, now).unwrap();
        let tasks = store.group_tasks("parent", "group").unwrap();
        for (task, (id, state, queue)) in tasks.iter().zip([
            ("one", "stopped", "queued"),
            ("two", "stopped", "dropped"),
            ("three", "interrupted", "queued"),
        ]) {
            assert_eq!(task.state.as_str(), state, "{id}");
            assert_eq!(task.ended, Some(30));
            assert_eq!(store.turn_state(id, 1).unwrap().unwrap().as_str(), state);
            assert_eq!(store.queued_of(id, true).unwrap()[0].1.state.as_str(), queue);
        }
        assert_eq!(tasks.len(), 3);
        let resumable: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM resumable_tasks WHERE task IN ('first','second'))",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!resumable);
    }
    discard(store);
}

#[test]
fn native_controls_a_subagents_stop_outlasts_every_way_lever_loses_its_work() {
    for lost in ["Lever is killed", "Lever ends", "the harness is gone"] {
        let mut store = store_in_temp("subagent-stop");
        let turn = begin_thread(&store, "book", "Chapter");
        let update = |store: &Store, session: &str, state: SubagentState| {
            let patch = SubagentPatch {
                origin: crate::store::SubagentOrigin::Launch,
                thread_id: "book",
                turn_number: turn,
                harness_session_id: session,
                title: Some(session),
                state: Some(state),
                error: None,
            };
            store.upsert_subagent(&patch, 11).unwrap().1.id
        };
        for session in ["asked", "declined", "left", "finished"] {
            let id = update(&store, session, SubagentState::Working);
            if session != "left" {
                store.mark_subagent_stopping(&id, true).unwrap();
            }
            if session == "declined" {
                store.mark_subagent_stopping(&id, false).unwrap();
            }
        }
        let ended = update(&store, "finished", SubagentState::Done);
        for id in [ended.as_str(), "missing"] {
            store.mark_subagent_stopping(id, true).unwrap();
            let marked: bool = store
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM meta WHERE key='stopping_subagent:'||?1)",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(!marked);
        }
        match lost {
            "Lever is killed" => {
                let path = store.path().to_owned();
                store.close().unwrap();
                store = Store::open(&path, 20).unwrap();
            }
            "Lever ends" => {
                store.interrupt_all_working(20).unwrap();
            }
            _ => {
                let ended = store.interrupt_thread_working("book", 20).unwrap();
                let told: Vec<_> = ended.subagents.iter().map(|(_, sub)| sub.state.as_str()).collect();
                assert_eq!(told, ["stopped", "interrupted", "interrupted"]);
            }
        }
        let record = store.get_thread("book").unwrap().unwrap();
        let states: Vec<_> = record.turns[0]
            .subagents
            .iter()
            .map(|sub| (sub.title.as_str(), sub.state.as_str()))
            .collect();
        assert_eq!(
            states,
            [
                ("asked", "stopped"),
                ("declined", "interrupted"),
                ("left", "interrupted"),
                ("finished", "done")
            ],
            "{lost}"
        );
        let marks: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM meta WHERE key GLOB 'stopping_subagent:*'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(marks, 0, "{lost}");
        discard(store);
    }
}

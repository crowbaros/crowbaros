use super::sides::{MOVED_FROM, check_copy_and_actions, check_moved_from, open_side, project, save_copy_and_actions};
use super::*;
use crowbar_protocol::lever::{ForkThread, ProjectIcon};

fn request(key: char) -> ForkThread {
    ForkThread {
        thread: "parent".into(),
        key: key.to_string().repeat(32),
        point: None,
        before: false,
    }
}

fn fork_columns(store: &Store) -> Vec<String> {
    let mut statement = store
        .conn
        .prepare("SELECT name FROM pragma_table_info('thread_forks')")
        .unwrap();
    statement
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn icons(store: &Store) -> Vec<(String, ProjectIcon, bool)> {
    let mut statement = store
        .conn
        .prepare("SELECT id,icon,pinned FROM projects ORDER BY id")
        .unwrap();
    statement
        .query_map([], |r| {
            Ok((r.get(0)?, ProjectIcon::from(r.get::<_, String>(1)?), r.get(2)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_v39_store_with_an_earlier_fork_table_drops_its_forks_and_keeps_threads_copies_and_main_data() {
    let store = store_in_temp("fork-migration-earlier");
    project(&store);
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute("UPDATE turns SET answer='Monday' WHERE thread_id='parent'", [])
        .unwrap();
    save_copy_and_actions(&store);
    store
        .conn
        .execute(
            "UPDATE threads SET moved_from_cwd='/work/Old',moved_from_folder=?1 WHERE id='parent'",
            [MOVED_FROM],
        )
        .unwrap();
    open_side(&store, 1);
    let (earlier, _) = store.fork_thread(&request('a'), 13).unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO project_copies(id,project,request_key,request,source_identity,branch,details)
             VALUES ('copy-2','p-notes','second','{}','folder','draft',
                 '{\"source\":{\"path\":\"/work/Notes\"},\"working\":{\"path\":\"/work/Notes-draft\",\"identity\":\"draft-folder\"}}');
             ALTER TABLE thread_forks DROP COLUMN folder_identity;
             ALTER TABLE thread_forks DROP COLUMN folder_fingerprint;
             ALTER TABLE thread_forks ADD COLUMN copy_id TEXT;
             UPDATE thread_forks SET copy_id='copy-2';
             UPDATE threads SET project_id='p-notes',cwd='/work/Notes-draft'
                 WHERE id IN (SELECT thread_id FROM thread_forks);
             UPDATE projects SET icon='pencil',pinned=1 WHERE id='p-book';
             UPDATE meta SET value='39' WHERE key='schema_version';",
        )
        .unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    for now in [14, 20] {
        let store = Store::open(&path, now).unwrap();
        let version: String = store
            .conn
            .query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION.to_string());
        let columns = fork_columns(&store);
        assert!(!columns.iter().any(|c| c == "copy_id"), "{columns:?}");
        assert!(columns.iter().any(|c| c == "folder_identity"), "{columns:?}");
        assert!(columns.iter().any(|c| c == "folder_fingerprint"), "{columns:?}");
        let forks: i64 = store
            .conn
            .query_row("SELECT count(*) FROM thread_forks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(forks, 0);
        check_copy_and_actions(&store);
        check_moved_from(&store);
        assert_eq!(
            icons(&store),
            [
                ("p-book".to_owned(), ProjectIcon::Pencil, true),
                ("p-notes".to_owned(), ProjectIcon::Folder, false)
            ]
        );
        assert_eq!(store.attached_children("parent", None).unwrap(), ["aside"]);
        let (setup, owners): (Option<String>, i64) = store
            .conn
            .query_row(
                "SELECT setup,(SELECT count(*) FROM threads WHERE copy_id='copy-2') FROM project_copies WHERE id='copy-2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((setup, owners), (None, 0));
        let saved = store.get_thread(&earlier).unwrap().unwrap();
        assert!(saved.fork.is_none() && saved.copy.is_none());
        assert_eq!(saved.cwd, "/work/Notes-draft");
        assert_eq!(saved.turns.len(), 1);
        assert_eq!(saved.turns[0].answer, "Monday");
        store.close().unwrap();
    }
    let store = Store::open(&path, 30).unwrap();
    let (later, origin) = store.fork_thread(&request('b'), 31).unwrap();
    assert_ne!(later, earlier);
    assert_eq!(origin.point.turn, 1);
    store.close().unwrap();
    let store = Store::open(&path, 40).unwrap();
    let saved = store.get_thread(&later).unwrap().unwrap();
    assert_eq!(saved.fork.unwrap().thread, "parent");
    assert_eq!(saved.turns[0].answer, "Monday");
    assert_eq!(store.fork_thread(&request('b'), 41).unwrap().0, later);
}

#[test]
fn a_v39_store_with_a_project_icon_gains_forks_and_keeps_its_sides_moves_and_copies() {
    let store = store_in_temp("fork-migration-from-39");
    project(&store);
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute("UPDATE turns SET answer='Monday' WHERE thread_id='parent'", [])
        .unwrap();
    save_copy_and_actions(&store);
    store
        .conn
        .execute(
            "UPDATE threads SET moved_from_cwd='/work/Old',moved_from_folder=?1 WHERE id='parent'",
            [MOVED_FROM],
        )
        .unwrap();
    open_side(&store, 1);
    store
        .conn
        .execute_batch(
            "UPDATE projects SET icon='terminal',pinned=1 WHERE id='p-notes';
             DROP INDEX completed_replies;
             DROP TABLE thread_forks;
             UPDATE meta SET value='39' WHERE key='schema_version';",
        )
        .unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    let version: String = store
        .conn
        .query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, schema::SCHEMA_VERSION.to_string());
    assert!(fork_columns(&store).iter().any(|c| c == "folder_fingerprint"));
    assert_eq!(
        icons(&store),
        [
            ("p-book".to_owned(), ProjectIcon::Folder, false),
            ("p-notes".to_owned(), ProjectIcon::Terminal, true)
        ]
    );
    check_copy_and_actions(&store);
    check_moved_from(&store);
    assert_eq!(store.attached_children("parent", None).unwrap(), ["aside"]);
    let (fork, origin) = store.fork_thread(&request('a'), 15).unwrap();
    assert_eq!(origin.point.turn, 1);
    store.close().unwrap();
    let store = Store::open(&path, 20).unwrap();
    let saved = store.get_thread(&fork).unwrap().unwrap();
    assert_eq!(saved.fork.unwrap().thread, "parent");
    assert_eq!(saved.turns[0].answer, "Monday");
    assert_eq!(icons(&store)[1].1, ProjectIcon::Terminal);
}

#[test]
fn fork_before_message_and_steer_keep_only_preceding_history_and_preserve_steer_timestamps() {
    use crowbar_protocol::lever::{ForkMessage, ForkPoint};

    let store = store_in_temp("fork-before-edit");
    project(&store);
    store
        .conn
        .execute(
            "UPDATE turns SET answer='Prefix one. Prefix two. Rest.' WHERE thread_id='parent' AND turn_number=1",
            [],
        )
        .unwrap();
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO steers(thread_id,turn_number,text,at,seq,created_at) VALUES
             ('parent',1,'First nudge',12,1,100),
             ('parent',1,'Second nudge',24,2,200)",
            [],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
             VALUES ('parent',2,'Second question','Second answer','done',300,310)",
            [],
        )
        .unwrap();

    let saved_parent = store.get_thread("parent").unwrap().unwrap();
    assert_eq!(saved_parent.turns[0].steered.len(), 2);
    assert_eq!(saved_parent.turns[0].steered[0].created_at, Some(100));
    assert_eq!(saved_parent.turns[0].steered[1].created_at, Some(200));

    let before_turn_2 = ForkThread {
        thread: "parent".into(),
        key: "a".repeat(32),
        point: Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Message,
        }),
        before: true,
    };
    let (fork_id, origin) = store.fork_thread(&before_turn_2, 400).unwrap();
    assert_eq!(
        origin.point,
        ForkPoint {
            turn: 2,
            message: ForkMessage::Message,
        }
    );
    assert!(origin.before);
    assert_eq!(origin.inherited_turns(), 1);
    assert_eq!(store.fork_thread(&before_turn_2, 401).unwrap().0, fork_id);
    assert!(
        store
            .fork_thread(
                &ForkThread {
                    before: false,
                    ..before_turn_2.clone()
                },
                401
            )
            .is_err()
    );
    let forked = store.get_thread(&fork_id).unwrap().unwrap();
    assert_eq!(forked.turns.len(), 1);
    assert_eq!(forked.turns[0].turn, 1);
    assert_eq!(forked.turns[0].answer, "Prefix one. Prefix two. Rest.");
    assert_eq!(forked.turns[0].steered.len(), 2);
    assert!(forked.fork.as_ref().unwrap().before);

    let before_steer_0 = ForkThread {
        thread: "parent".into(),
        key: "b".repeat(32),
        point: Some(ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(0),
        }),
        before: true,
    };
    let (s0_id, s0_origin) = store.fork_thread(&before_steer_0, 402).unwrap();
    assert_eq!(
        s0_origin.point,
        ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(0),
        }
    );
    assert!(s0_origin.before);
    assert!(
        store
            .fork_thread(
                &ForkThread {
                    thread: "parent".into(),
                    key: "b".repeat(32),
                    point: Some(ForkPoint {
                        turn: 1,
                        message: ForkMessage::Message,
                    }),
                    before: false,
                },
                402
            )
            .is_err()
    );
    let s0 = store.get_thread(&s0_id).unwrap().unwrap();
    assert_eq!(s0.turns.len(), 1);
    assert_eq!(s0.turns[0].answer, "Prefix one. ");
    assert!(s0.turns[0].steered.is_empty());

    let before_steer_1 = ForkThread {
        thread: "parent".into(),
        key: "c".repeat(32),
        point: Some(ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(1),
        }),
        before: true,
    };
    let (s1_id, s1_origin) = store.fork_thread(&before_steer_1, 403).unwrap();
    assert_eq!(
        s1_origin.point,
        ForkPoint {
            turn: 1,
            message: ForkMessage::Steer(1),
        }
    );
    assert!(s1_origin.before);
    let s1 = store.get_thread(&s1_id).unwrap().unwrap();
    assert_eq!(s1.turns.len(), 1);
    assert_eq!(s1.turns[0].answer, "Prefix one. Prefix two. ");
    assert_eq!(s1.turns[0].steered.len(), 1);
    assert_eq!(s1.turns[0].steered[0].text, "First nudge");
    assert_eq!(s1.turns[0].steered[0].created_at, Some(100));

    let path = store.path().to_owned();
    store.close().unwrap();
    let reopened = Store::open(&path, 405).unwrap();
    assert_eq!(reopened.fork_thread(&before_turn_2, 406).unwrap().0, fork_id);
    assert!(
        reopened
            .fork_thread(
                &ForkThread {
                    before: false,
                    ..before_turn_2.clone()
                },
                406
            )
            .is_err()
    );
    let reloaded = reopened.get_thread(&s0_id).unwrap().unwrap();
    assert!(reloaded.fork.as_ref().unwrap().before);
    assert_eq!(reloaded.fork.as_ref().unwrap().point, before_steer_0.point.unwrap());

    reopened
        .conn
        .execute(
            "UPDATE turns SET state='failed', answer='' WHERE thread_id='parent' AND turn_number=1",
            [],
        )
        .unwrap();
    let after_failed = ForkThread {
        thread: "parent".into(),
        key: "g".repeat(32),
        point: Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Message,
        }),
        before: true,
    };
    let (after_failed_id, after_failed_origin) = reopened.fork_thread(&after_failed, 407).unwrap();
    assert!(after_failed_origin.before);
    assert_eq!(after_failed_origin.point.turn, 2);
    assert_eq!(reopened.get_thread(&after_failed_id).unwrap().unwrap().turns.len(), 1);

    for invalid in [
        ForkThread {
            thread: "parent".into(),
            key: "d".repeat(32),
            point: Some(ForkPoint {
                turn: 1,
                message: ForkMessage::Message,
            }),
            before: true,
        },
        ForkThread {
            thread: "parent".into(),
            key: "e".repeat(32),
            point: Some(ForkPoint {
                turn: 1,
                message: ForkMessage::Reply,
            }),
            before: true,
        },
        ForkThread {
            thread: "parent".into(),
            key: "f".repeat(32),
            point: None,
            before: true,
        },
    ] {
        assert!(reopened.fork_thread(&invalid, 408).is_err());
    }
}

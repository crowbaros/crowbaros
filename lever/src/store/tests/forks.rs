use super::sides::{MOVED_FROM, check_copy_and_actions, check_moved_from, open_side, project, save_copy_and_actions};
use super::*;
use crowbar_protocol::lever::ForkThread;

fn request(key: char) -> ForkThread {
    ForkThread {
        thread: "parent".into(),
        key: key.to_string().repeat(32),
        point: None,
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

#[test]
fn a_v38_store_with_an_earlier_fork_table_keeps_its_sides_moves_and_copies_and_forks_again() {
    let store = store_in_temp("fork-migration-38");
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
             VALUES ('copy-2','p-notes','second','{}','folder','draft','{\"source\":{\"path\":\"/work/Notes\"}}');
             ALTER TABLE thread_forks DROP COLUMN folder_identity;
             ALTER TABLE thread_forks DROP COLUMN folder_fingerprint;
             ALTER TABLE thread_forks ADD COLUMN copy_id TEXT;
             UPDATE thread_forks SET copy_id='copy-2';
             UPDATE meta SET value='38' WHERE key='schema_version';",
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
        check_copy_and_actions(&store);
        check_moved_from(&store);
        let setup: Option<String> = store
            .conn
            .query_row("SELECT setup FROM project_copies WHERE id='copy-2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(setup.as_deref(), Some(r#""used""#));
        assert_eq!(store.attached_children("parent", None).unwrap(), ["aside"]);
        let saved = store.get_thread(&earlier).unwrap().unwrap();
        let origin = saved.fork.unwrap();
        assert_eq!(origin.thread, "parent");
        assert!(origin.copy.is_none() && saved.copy.is_none());
        assert_eq!(saved.turns.len(), 1);
        assert_eq!(saved.turns[0].answer, "Monday");
        assert_eq!(store.fork_thread(&request('a'), now + 1).unwrap().0, earlier);
        store.close().unwrap();
    }
    let store = Store::open(&path, 30).unwrap();
    let (later, origin) = store.fork_thread(&request('b'), 31).unwrap();
    assert_ne!(later, earlier);
    assert_eq!(origin.point.turn, 1);
    let side = ForkThread {
        thread: "aside".into(),
        ..request('c')
    };
    assert!(store.fork_thread(&side, 32).is_err());
    assert_eq!(store.attached_children("parent", None).unwrap(), ["aside"]);
}

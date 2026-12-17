use super::sides::{MOVED_FROM, check_copy_and_actions, check_moved_from, open_side, project, save_copy_and_actions};
use super::*;
use crowbar_protocol::lever::{ForkThread, ProjectIcon};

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
fn a_v38_store_with_an_earlier_fork_table_keeps_its_sides_moves_and_copies_and_forks_again() {
    check_earlier_fork_upgrade(38);
}

#[test]
fn a_v39_store_with_an_earlier_fork_table_also_keeps_its_project_icons() {
    check_earlier_fork_upgrade(39);
}

fn check_earlier_fork_upgrade(version: u32) {
    let store = store_in_temp(&format!("fork-migration-{version}"));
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
    let (twin, _) = store.fork_thread(&request('t'), 13).unwrap();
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
                 WHERE id IN (SELECT thread_id FROM thread_forks);",
        )
        .unwrap();
    let owner = earlier.clone().min(twin.clone());
    let icon = if version >= 39 {
        store
            .conn
            .execute("UPDATE projects SET icon='pencil' WHERE id='p-book'", [])
            .unwrap();
        ProjectIcon::Pencil
    } else {
        store.conn.execute("ALTER TABLE projects DROP COLUMN icon", []).unwrap();
        ProjectIcon::Folder
    };
    store
        .conn
        .execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [version.to_string()],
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
        assert_eq!(
            icons(&store),
            [
                ("p-book".to_owned(), icon.clone(), false),
                ("p-notes".to_owned(), ProjectIcon::Folder, false)
            ]
        );
        let setup: Option<String> = store
            .conn
            .query_row("SELECT setup FROM project_copies WHERE id='copy-2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(setup.as_deref(), Some(r#""used""#));
        assert_eq!(store.attached_children("parent", None).unwrap(), ["aside"]);
        let saved = store.get_thread(&earlier).unwrap().unwrap();
        let origin = saved.fork.unwrap();
        assert_eq!(origin.thread, "parent");
        let owned = |thread: &str| store.get_thread(thread).unwrap().unwrap().copy.map(|c| c.copy_id);
        assert_eq!(owned(&owner).as_deref(), Some("copy-2"));
        assert_eq!(owned(if owner == earlier { &twin } else { &earlier }), None);
        assert!(
            store
                .reserved_project_folders()
                .unwrap()
                .iter()
                .any(|f| f.path == "/work/Notes-draft" && f.identity == "draft-folder")
        );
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

type Owners = (Option<String>, Option<String>, Option<String>);

fn owners_after_earlier_fork_upgrade(name: &str, hold: &str) -> Owners {
    let store = store_in_temp(name);
    project(&store);
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    store
        .conn
        .execute("UPDATE turns SET answer='Monday' WHERE thread_id='parent'", [])
        .unwrap();
    save_copy_and_actions(&store);
    let (first, _) = store.fork_thread(&request('a'), 13).unwrap();
    let (second, _) = store.fork_thread(&request('t'), 13).unwrap();
    let (first, second) = (first.clone().min(second.clone()), first.max(second));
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
             UPDATE meta SET value='39' WHERE key='schema_version';",
        )
        .unwrap();
    store.conn.execute_batch(&hold.replace("{first}", &first)).unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    let owned = |thread: &str| store.get_thread(thread).unwrap().unwrap().copy.map(|c| c.copy_id);
    let setup = store
        .conn
        .query_row("SELECT setup FROM project_copies WHERE id='copy-2'", [], |r| r.get(0))
        .unwrap();
    (owned(&first), owned(&second), setup)
}

#[test]
fn the_earlier_fork_upgrade_leaves_a_reserved_or_unfinished_copy_unowned() {
    let copy = Some("copy-2".to_owned());
    assert_eq!(
        owners_after_earlier_fork_upgrade("fork-owner-free", ""),
        (copy.clone(), None, Some(r#""used""#.to_owned()))
    );
    let review = r#"{"review":"setup"}"#;
    let attempt = r#"{"attempt":{"thread":"parent","run":"run","action":"setup","result":null}}"#;
    for (name, hold, setup) in [
        (
            "fork-owner-reserved",
            "INSERT INTO launch_requests(caller,request_id,digest,preparing_copy)
             VALUES ('caller','launch',x'00','copy-2');"
                .to_owned(),
            None,
        ),
        (
            "fork-owner-unclaimed",
            "UPDATE threads SET project_state='pending' WHERE id IN (SELECT thread_id FROM thread_forks);".to_owned(),
            None,
        ),
        (
            "fork-owner-review",
            format!("UPDATE project_copies SET setup='{review}' WHERE id='copy-2';"),
            Some(review),
        ),
        (
            "fork-owner-attempt",
            format!("UPDATE project_copies SET setup='{attempt}' WHERE id='copy-2';"),
            Some(attempt),
        ),
    ] {
        assert_eq!(
            owners_after_earlier_fork_upgrade(name, &hold),
            (None, None, setup.map(str::to_owned)),
            "{name}"
        );
    }
}

#[test]
fn the_earlier_fork_upgrade_gives_a_copy_to_the_first_fork_whose_project_is_chosen() {
    let copy = Some("copy-2".to_owned());
    for (name, hold) in [
        (
            "fork-owner-pending",
            "UPDATE threads SET project_state='pending' WHERE id='{first}';",
        ),
        (
            "fork-owner-choices",
            "UPDATE threads SET project_choices='[]' WHERE id='{first}';",
        ),
    ] {
        assert_eq!(
            owners_after_earlier_fork_upgrade(name, hold),
            (None, copy.clone(), Some(r#""used""#.to_owned())),
            "{name}"
        );
    }
}

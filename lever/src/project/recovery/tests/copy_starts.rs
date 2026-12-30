use super::*;
use crate::project::recovery::copy::{SavedStart, available};
use crowbar_protocol::lever::{CopyExclusion, CopyFolder};

fn source(kit: &Kit) -> CopyFolder {
    CopyFolder {
        path: kit.scope.folders[0].path.clone(),
        identity: kit.scope.folders[0].identity.clone(),
    }
}

fn start(kit: &Kit) -> SavedStart {
    SavedStart {
        point: "point".into(),
        scope: kit.scope.clone(),
        registered: kit.registered.clone(),
    }
}

#[test]
fn a_copy_waiting_for_a_restore_loses_permission_at_its_deadline() {
    let kit = Kit::new();
    kit.begin("point");
    assert!(kit.keeper.settled());
    let point = start(&kit);
    let restoring = kit.keeper.restoring.lock().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_millis(10);
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| sent.send(point.retained(&kit.keeper, "p", deadline).map(drop)).unwrap());
        let result = received.recv_timeout(Duration::from_secs(5));
        drop(restoring);
        assert_eq!(result.unwrap(), Err(ProjectError::Cancelled));
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    assert!(point.retained(&kit.keeper, "p", deadline).is_ok());
}

#[test]
fn a_missing_saved_book_refuses_the_start_without_creating_a_database() {
    let kit = Kit::new();
    let path = Keeper::file(&kit.outer.join("state"));
    assert!(!path.exists());
    let error = start(&kit).read(&kit.keeper, "p", &source(&kit)).err().unwrap();
    assert_eq!(error, crate::project::copies::unavailable());
    assert!(!path.exists());
}

#[test]
fn nested_roots_each_give_only_their_own_files_in_either_order() {
    for nested_first in [false, true] {
        let mut kit = Kit::new();
        kit.write("page", "book");
        kit.write("notes/page", "notes");
        kit.scope.folders.push(folder(&kit.root.join("notes")));
        if nested_first {
            kit.scope.folders.reverse();
        }
        kit.begin("point");
        for root in &kit.scope.folders {
            let source = CopyFolder {
                path: root.path.clone(),
                identity: root.identity.clone(),
            };
            let files = start(&kit).read(&kit.keeper, "p", &source).unwrap();
            assert_eq!(files.paths().collect::<Vec<_>>(), [(Path::new("page"), false)]);
            let expected = if root.path == kit.scope.cwd { "book" } else { "notes" };
            assert_eq!(files.file(Path::new("page")).unwrap().0, expected.as_bytes());
        }
    }
}

#[test]
fn neither_an_old_nor_a_new_nested_root_belongs_in_the_selected_folder() {
    for separate_when_saved in [true, false] {
        let mut kit = Kit::new();
        kit.write("page", "draft");
        kit.write("notes/page", "separate");
        let notes = folder(&kit.root.join("notes"));
        if separate_when_saved {
            kit.scope.folders.push(notes.clone());
        }
        kit.begin("point");
        let mut asked = start(&kit);
        if separate_when_saved {
            asked.scope.folders.pop();
        } else {
            asked.scope.folders.push(notes);
        }
        let saved = asked.read(&kit.keeper, "p", &source(&kit)).unwrap();
        assert_eq!(saved.paths().collect::<Vec<_>>(), [(Path::new("page"), false)]);
        assert_eq!(saved.omissions.get(&CopyExclusion::NotKept), Some(&1));
    }
}

#[test]
fn a_saved_start_belongs_to_the_exact_project_and_folder_and_needs_its_files() {
    let kit = Kit::new();
    kit.write("draft", PNG);
    kit.begin("point");
    let asked = start(&kit);
    let root = source(&kit);
    let state = kit.outer.join("state");
    assert!(kit.keeper.settled());
    assert_eq!(available(&state, "p", &root).unwrap(), ["point"]);
    assert!(available(&state, "elsewhere", &root).unwrap().is_empty());
    assert!(asked.read(&kit.keeper, "elsewhere", &root).is_err());
    for other in [
        CopyFolder {
            path: kit.full("other"),
            ..root.clone()
        },
        CopyFolder {
            identity: "elsewhere".into(),
            ..root.clone()
        },
    ] {
        assert!(available(&state, "p", &other).unwrap().is_empty());
        assert!(asked.read(&kit.keeper, "p", &other).is_err());
    }
    let mut rebound = start(&kit);
    rebound.scope.folders[0].identity = "replacement".into();
    assert!(rebound.read(&kit.keeper, "p", &root).is_err());
    rebound.scope.folders.clear();
    assert!(rebound.read(&kit.keeper, "p", &root).is_err());
    kit.write("draft", "live");
    let book = kit.book();
    for damage in ["UPDATE contents SET data=x'00'", "DELETE FROM contents"] {
        book.conn.execute(damage, []).unwrap();
        let files = asked.read(&kit.keeper, "p", &root).unwrap();
        let error = files.file(Path::new("draft")).unwrap_err();
        assert!(error.message().contains("recovery point"), "{error:?}");
        assert_eq!(kit.text("draft"), "live");
    }
    book.conn.execute("DELETE FROM points", []).unwrap();
    assert!(available(&state, "p", &root).unwrap().is_empty());
    assert!(asked.read(&kit.keeper, "p", &root).is_err());
}

#[test]
fn saved_choices_on_upgrade_work_before_a_writer_opens_the_book() {
    let kit = Kit::new();
    kit.write("draft", "before");
    kit.begin("point");
    fs::File::create(kit.root.join("too-large"))
        .unwrap()
        .set_len(20 << 20)
        .unwrap();
    kit.begin("partial");
    assert!(kit.keeper.settled());
    let state = kit.outer.join("state");
    let book = kit.book();
    book.conn.execute("DROP TABLE copy_coverage", []).unwrap();
    assert_eq!(available(&state, "p", &source(&kit)).unwrap(), ["point"]);
    assert!(!book.conn.table_exists(None, "copy_coverage").unwrap());
    let files = start(&kit).read(&kit.keeper, "p", &source(&kit)).unwrap();
    assert_eq!(files.file(Path::new("draft")).unwrap().0, b"before");
    let reopened =
        rusqlite::Connection::open_with_flags(Keeper::file(&state), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert!(!reopened.table_exists(None, "copy_coverage").unwrap());
}

#[test]
fn the_start_uses_only_coverage_before_the_turn_and_reads_older_points_conservatively() {
    let kit = Kit::new();
    kit.write("draft", "before");
    kit.write(".env", "omit");
    kit.write("target/build", "omit");
    kit.write(".gitignore", "secret-name\n");
    kit.write("secret-name", "omit");
    let before = kit.begin("point");
    fs::File::create(kit.root.join("too-large"))
        .unwrap()
        .set_len(20 << 20)
        .unwrap();
    kit.end("point", &before);
    kit.begin("partial");
    assert!(kit.keeper.settled());
    let root = source(&kit);
    let state = kit.outer.join("state");
    assert_eq!(available(&state, "p", &root).unwrap(), ["point"]);
    let partial = SavedStart {
        point: "partial".into(),
        ..start(&kit)
    };
    assert!(partial.read(&kit.keeper, "p", &root).is_err());
    let asked = start(&kit);
    let files = asked.read(&kit.keeper, "p", &root).unwrap();
    assert_eq!(files.file(Path::new("draft")).unwrap().0, b"before");
    assert_eq!(
        files.omissions,
        BTreeMap::from([
            (CopyExclusion::Sensitive, 1),
            (CopyExclusion::Generated, 1),
            (CopyExclusion::Ignored, 1)
        ])
    );
    drop(files);
    let book = kit.book();
    let saved: String = book
        .conn
        .query_row("SELECT omissions FROM copy_coverage WHERE point='point'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(!saved.contains("secret-name") && !saved.contains(".env"));
    book.conn.execute("DELETE FROM copy_coverage", []).unwrap();
    assert!(asked.read(&kit.keeper, "p", &root).is_err());
    assert!(available(&state, "p", &root).unwrap().is_empty());
    book.conn
        .execute("UPDATE points SET partial=0 WHERE id='point'", [])
        .unwrap();
    assert_eq!(available(&state, "p", &root).unwrap(), ["point"]);
    assert_eq!(
        asked
            .read(&kit.keeper, "p", &root)
            .unwrap()
            .file(Path::new("draft"))
            .unwrap()
            .0,
        b"before"
    );
}

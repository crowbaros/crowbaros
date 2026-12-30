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
    rebound.scope.excluded.insert(kit.root.join("other"));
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

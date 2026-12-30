use super::super::ChangeTarget;
use super::*;
use crate::project::history::Scope;
use crate::project::recovery::Reported;
use std::collections::BTreeSet;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

struct Edited {
    store: Store,
    root: PathBuf,
}

impl Edited {
    fn new(name: &str) -> Self {
        let store = store_in_temp(name);
        let root = store.path().parent().unwrap().canonicalize().unwrap().join("book");
        std::fs::create_dir_all(root.join("part/sub")).unwrap();
        for file in ["chapter", "part/chapter"] {
            std::fs::write(root.join(file), "text").unwrap();
        }
        Self { store, root }
    }

    fn thread(&self, id: &str, cwd: &Path) {
        begin_thread(&self.store, id, "Chapter");
        let set = "UPDATE threads SET cwd=?1 WHERE id=?2";
        self.store.conn.execute(set, params![cwd.to_str(), id]).unwrap();
    }

    fn edits(&self, thread: &str, path: &str) {
        self.store.files_edited(thread, 1, &[path.into()], 13).unwrap();
    }

    fn target(&self, thread: &str) -> ChangeTarget {
        let id = "SELECT id FROM turns WHERE thread_id=?1";
        ChangeTarget {
            id: self.store.conn.query_row(id, [thread], |row| row.get(0)).unwrap(),
            project: "p".into(),
            scope: Scope {
                cwd: String::new(),
                folders: Vec::new(),
                excluded: BTreeSet::new(),
                excluded_identities: BTreeSet::new(),
            },
            compared: true,
        }
    }

    fn reported(&self, thread: &str) -> Reported {
        (self.store.turn_reports(self.target(thread).id))(&BTreeSet::new()).unwrap()
    }

    fn full(&self, path: &str) -> String {
        self.root.join(path).to_str().unwrap().to_owned()
    }
}

#[test]
fn an_edit_belongs_to_the_file_a_link_led_to_when_it_was_reported() {
    let book = Edited::new("recovery-links");
    let alias = book.root.with_file_name("alias");
    symlink(&book.root, &alias).unwrap();
    symlink("part/sub", book.root.join("sub")).unwrap();
    symlink("chapter", book.root.join("other-name")).unwrap();
    book.thread("own", &book.root);
    book.thread("beside", &alias);
    book.edits("own", "sub/../chapter");
    book.edits("beside", "chapter");
    book.edits("beside", "other-name");
    book.edits("beside", "gone/new");
    std::fs::remove_file(&alias).unwrap();
    std::fs::remove_file(book.root.join("other-name")).unwrap();
    std::fs::remove_file(book.root.join("sub")).unwrap();
    let reported = book.reported("own");
    assert_eq!(reported.own, BTreeSet::from([book.full("part/chapter")]));
    let during: Vec<_> = reported.during.into_keys().collect();
    assert_eq!(during, [book.full("chapter"), book.full("gone/new")]);
}

#[test]
fn reporting_a_folder_link_in_either_order_keeps_only_independent_evidence() {
    for (reverse, link) in [(false, "current"), (true, "current"), (true, "current/")] {
        let book = Edited::new("recovery-batch");
        symlink("part", book.root.join("current")).unwrap();
        symlink("current", book.root.join("indirect")).unwrap();
        symlink("indirect/sub", book.root.join("below")).unwrap();
        symlink("part/sub", book.root.join("independent")).unwrap();
        book.thread("own", &book.root);
        book.thread("other", &book.root);
        let mut paths = vec![
            link.into(),
            book.root.join("current/chapter"),
            "indirect/draft".into(),
            "below/page".into(),
            "independent/notes".into(),
            "chapter".into(),
        ];
        if reverse {
            paths.reverse();
        }
        book.store.files_edited("own", 1, &paths, 13).unwrap();
        assert_eq!(
            book.reported("own").own,
            BTreeSet::from([book.full("chapter"), book.full("part/sub/notes")])
        );
        assert!(book.reported("other").during.contains_key(&book.full("part/chapter")));
        book.edits("own", "part/chapter");
        assert!(book.reported("own").own.contains(&book.full("part/chapter")));
    }
}

#[test]
fn a_trailing_slash_on_a_reported_link_does_not_make_edits_through_it_certain() {
    let book = Edited::new("recovery-batch");
    symlink("part", book.root.join("current")).unwrap();
    book.thread("own", &book.root);
    book.store
        .files_edited("own", 1, &["current/".into(), "current/chapter".into()], 13)
        .unwrap();
    assert!(book.reported("own").own.is_empty());
}

#[test]
fn a_report_that_can_mean_the_link_or_lost_its_folder_proves_nothing_for_the_turn_itself() {
    let book = Edited::new("recovery-moved-link");
    symlink("chapter", book.root.join("moved")).unwrap();
    book.thread("own", &book.root);
    book.thread("beside", &book.root);
    for thread in ["own", "beside"] {
        book.edits(thread, "moved");
        book.edits(thread, "gone/../part/chapter");
    }
    let reported = book.reported("own");
    assert!(reported.own.is_empty());
    let during: Vec<_> = reported.during.into_keys().collect();
    assert_eq!(during, [book.full("chapter"), book.full("part/chapter")]);
    book.edits("own", "chapter");
    assert_eq!(book.reported("own").own, BTreeSet::from([book.full("chapter")]));
}

#[test]
fn an_edit_of_a_deleted_thread_counts_without_its_name_until_no_turn_needs_it() {
    let book = Edited::new("recovery-deleted");
    let kept = || -> Vec<(Option<String>, String)> {
        let mut query = book
            .store
            .conn
            .prepare("SELECT thread_id,path FROM recovery_edits")
            .unwrap();
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    book.store.conn.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    book.thread("own", &book.root);
    book.thread("beside", &book.root);
    book.store.begin_recovery_point(&book.target("own")).unwrap();
    book.store.conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    book.edits("own", "chapter");
    book.edits("beside", "chapter");
    let chapter = book.full("chapter");
    assert_eq!(
        book.reported("own").during[&chapter],
        BTreeSet::from(["beside".to_owned()])
    );
    book.store.delete_thread("beside", 20).unwrap();
    assert!(kept().contains(&(None, chapter.clone())));
    assert_eq!(book.reported("own").during[&chapter], BTreeSet::from([String::new()]));
    book.store.delete_thread("own", 21).unwrap();
    assert!(kept().is_empty());
}

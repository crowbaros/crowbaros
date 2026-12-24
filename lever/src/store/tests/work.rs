use super::desktop::{launch, task};
use super::*;
use crate::store::{AssignmentKind, ReviewFolder, ReviewGroup, ReviewPlan, Work};
use crowbar_protocol::lever::TaskKind;
use rusqlite::Connection;

fn work(key: &str) -> ReviewGroup {
    let mut request: ReviewGroup = task().into();
    request.key = key.into();
    request.assignment = AssignmentKind::Work(Work::default());
    request
}

fn give(store: &Store, child: &str, mode: &str) -> String {
    let plan = ReviewPlan::Work {
        child: child.into(),
        name: "Example".into(),
        mode: mode.into(),
        own_mode: mode.into(),
        session_id: None,
    };
    let folder = ReviewFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    };
    let (_, tasks) = store.begin_review(&work(child), &folder, &[plan], 12).unwrap();
    tasks[0].id.clone()
}

#[test]
fn a_store_from_before_work_keeps_its_tasks_and_takes_work() {
    let store = store_in_temp("work-upgrade");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    let mut desktop = ReviewGroup::desktop(task());
    desktop.key = "desktop".into();
    launch(&store, &task().into(), "review");
    launch(&store, &desktop, "desktop");
    store.close().unwrap();
    let earlier = Connection::open(&path).unwrap();
    earlier
        .execute_batch(
            "ALTER TABLE task_groups RENAME COLUMN kind TO saved;
             ALTER TABLE task_groups ADD COLUMN kind TEXT NOT NULL DEFAULT 'review'
                 CHECK(kind IN ('review','research','desktop'));
             UPDATE task_groups SET kind=saved;
             ALTER TABLE task_groups DROP COLUMN saved;",
        )
        .unwrap();
    earlier
        .execute("UPDATE meta SET value=?1 WHERE key='schema_version'", ["61"])
        .unwrap();
    drop(earlier);
    let store = Store::open(&path, 20).unwrap();
    for kind in ["review", "desktop"] {
        assert_eq!(store.task_parent(kind).unwrap().unwrap().kind.as_str(), kind);
        assert!(store.work_link(kind).unwrap().is_none(), "{kind}");
    }
    give(&store, "child", "full-access");
    assert_eq!(store.task_parent("child").unwrap().unwrap().kind, TaskKind::Work);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_work_child_is_held_until_it_is_independent_and_is_never_a_restricted_session() {
    let store = store_in_temp("work-link");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    let id = give(&store, "child", "accept-edits");
    let link = store.work_link("child").unwrap().unwrap();
    assert_eq!((link.parent.as_str(), link.mode.as_str()), ("parent", "accept-edits"));
    assert!(link.works_beside() && link.same_folder);
    assert!(store.review_session("child", &link.instance).unwrap().is_none());
    assert!(store.desktop_assignment("child").unwrap().is_none());
    store
        .conn
        .execute("UPDATE threads SET cwd='/other' WHERE id='parent'", [])
        .unwrap();
    assert!(!store.work_link("child").unwrap().unwrap().same_folder);
    assert!(!store.promote("child", &id).unwrap().is_empty());
    assert!(store.work_link("child").unwrap().is_none());
    assert!(store.review_session("child", &link.instance).unwrap().is_none());
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn only_children_of_parents_that_changed_are_checked_again() {
    let store = store_in_temp("work-changed");
    let path = store.path().to_owned();
    for parent in ["parent", "other"] {
        begin_thread(&store, parent, "Check");
    }
    give(&store, "child", "full-access");
    let checked = |store: &Store| -> Vec<String> {
        let links = store.take_work_to_keep().unwrap();
        links.into_iter().map(|link| link.side).collect()
    };
    store.set_thread_mode("parent", "ask-first", 13).unwrap();
    assert_eq!(checked(&store), ["child"]);
    assert!(checked(&store).is_empty());
    store.set_thread_mode("other", "plan", 14).unwrap();
    store.set_thread_mode("child", "plan", 15).unwrap();
    assert!(checked(&store).is_empty());
    store.close().unwrap();
    let store = Store::open(&path, 20).unwrap();
    assert_eq!(checked(&store), ["child"], "once after Lever starts");
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

struct Family {
    store: Store,
}

impl Family {
    fn new(name: &str) -> Self {
        let store = store_in_temp(name);
        begin_thread(&store, "parent", "Check");
        store.finish_turn("parent", 1, &TurnState::Done, None, 5).unwrap();
        Self { store }
    }

    /// Gives `child` work at 12 with the files the parent expects it to change.
    fn give(&self, child: &str, files: &[&str]) {
        let mut request = work(child);
        request.assignment = AssignmentKind::Work(Work {
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            ..Work::default()
        });
        let plan = ReviewPlan::Work {
            child: child.into(),
            name: child.into(),
            mode: "full-access".into(),
            own_mode: "full-access".into(),
            session_id: None,
        };
        let folder = ReviewFolder {
            cwd: "/tmp".into(),
            identity: "folder".into(),
        };
        self.store.begin_review(&request, &folder, &[plan], 12).unwrap();
        self.store.note_overlaps(child, 1, 12).unwrap();
    }

    fn edits(&self, thread: &str, turn: u64, path: &str, at: i64) -> Vec<(String, u64)> {
        self.store.files_edited(thread, turn, vec![path.into()], at).unwrap();
        self.store.note_overlaps(thread, turn, at).unwrap()
    }

    fn ends(&self, thread: &str, at: i64) {
        self.store.finish_turn(thread, 1, &TurnState::Done, None, at).unwrap();
        self.store.finish_task(thread, 1, at).unwrap();
        self.store.note_overlaps(thread, 1, at).unwrap();
    }

    fn compares(&self, thread: &str, files: &[&str]) {
        let files: Vec<_> = files
            .iter()
            .map(|path| serde_json::json!({"path":path,"kind":"modified","detail":"text"}))
            .collect();
        self.store
            .conn
            .execute("INSERT OR IGNORE INTO projects(id,name) VALUES ('p','Example')", [])
            .unwrap();
        self.store
            .conn
            .execute(
                "INSERT INTO turn_changes(turn_id,project,files,file_count,incomplete)
                 SELECT id,'p',?2,?3,0 FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1",
                rusqlite::params![thread, serde_json::json!(files).to_string(), files.len() as i64],
            )
            .unwrap();
        self.store.note_overlaps(thread, 1, 40).unwrap();
    }

    fn warnings(&self, child: &str) -> Vec<String> {
        let (_, task) = self.store.child_assignment(child, Some(1)).unwrap().unwrap();
        task.overlaps
            .iter()
            .map(crowbar_protocol::lever::WorkOverlap::warning)
            .collect()
    }

    fn close(self) {
        let path = self.store.path().to_owned();
        self.store.close().unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn two_children_are_warned_about_the_file_both_edited_and_about_nothing_else() {
    let family = Family::new("overlap-edited");
    family.give("one", &[]);
    family.give("two", &[]);
    assert!(family.edits("one", 1, "/tmp/src/a.rs", 13).is_empty());
    assert!(family.edits("two", 1, "/tmp/src/b.rs", 14).is_empty());
    assert!(family.warnings("one").is_empty() && family.warnings("two").is_empty());
    let mut changed = family.edits("two", 1, "/tmp/src/../src/a.rs", 15);
    changed.sort();
    assert_eq!(changed, [("one".to_owned(), 1), ("two".to_owned(), 1)]);
    assert_eq!(family.warnings("one"), ["src/a.rs also edited by “Work with two”."]);
    assert_eq!(family.warnings("two"), ["src/a.rs also edited by “Work with one”."]);
    assert!(family.edits("two", 1, "src/a.rs", 16).is_empty());
    family.ends("one", 20);
    family.ends("two", 21);
    assert_eq!(family.warnings("one").len(), 1);
    family.close();
}

#[test]
fn an_edit_the_parent_made_before_the_child_began_or_after_it_reported_is_no_overlap() {
    let family = Family::new("overlap-order");
    family.store.create_turn("parent", "Go on", None, None, 6).unwrap();
    family.edits("parent", 2, "/tmp/a.rs", 11);
    family.give("one", &[]);
    assert!(family.edits("one", 1, "/tmp/a.rs", 13).is_empty());
    assert_eq!(family.edits("parent", 2, "/tmp/a.rs", 14), [("one".to_owned(), 1)]);
    assert_eq!(family.warnings("one"), ["a.rs also edited by the parent."]);
    family.close();

    let family = Family::new("overlap-return");
    family.give("one", &[]);
    family.edits("one", 1, "/tmp/a.rs", 13);
    family.store.finish_turn("one", 1, &TurnState::Done, None, 14).unwrap();
    let ready = family.store.finish_task("one", 1, 14).unwrap().unwrap().ready.unwrap();
    family.store.begin_result_turn(&ready, "Results", 14).unwrap();
    assert!(family.edits("parent", 2, "/tmp/a.rs", 14).is_empty());
    assert!(family.warnings("one").is_empty());
    family.close();
}

#[test]
fn files_the_parent_expects_two_children_to_change_warn_only_while_both_work() {
    for (one, two, meets) in [
        ("src", "src/a.rs", Some("src/a.rs")),
        ("./docs/a.md", "docs/a.md", Some("docs/a.md")),
        ("src", "src2/a.rs", None),
        ("docs/a.md", "docs/b.md", None),
    ] {
        let family = Family::new("overlap-expected");
        family.give("one", &[one]);
        assert!(family.warnings("one").is_empty());
        family.give("two", &[two]);
        let expected: Vec<_> = meets
            .map(|file| format!("{file} may also be changed by “Work with one”."))
            .into_iter()
            .collect();
        assert_eq!(family.warnings("two"), expected, "{one} {two}");
        assert_eq!(family.warnings("one").len(), expected.len());
        family.ends("one", 20);
        assert!(family.warnings("one").is_empty() && family.warnings("two").is_empty());
        family.close();
    }
}

#[test]
fn what_was_only_expected_is_not_repeated_after_lever_was_killed() {
    let family = Family::new("overlap-killed");
    family.give("one", &["a.md"]);
    family.give("two", &["a.md"]);
    assert_eq!(family.warnings("one").len(), 1);
    family
        .store
        .conn
        .execute(
            "UPDATE turns SET state='interrupted',ended_at=20 WHERE thread_id='two'",
            [],
        )
        .unwrap();
    assert!(family.warnings("one").is_empty());
    family.close();
}

#[test]
fn a_change_nobody_reported_is_unattributed_and_a_reported_one_belongs_to_who_said_so() {
    let family = Family::new("overlap-unknown");
    family.give("one", &[]);
    family.give("two", &[]);
    family.edits("one", 1, "/tmp/a.rs", 13);
    for child in ["one", "two"] {
        family.ends(child, 20);
        family.compares(child, &["a.rs", "notes.md"]);
    }
    assert_eq!(
        family.warnings("one"),
        ["notes.md changed while “Work with two” worked too. Lever can’t tell who changed it."]
    );
    let files = serde_json::json!(family.store.work_files("one", 1).unwrap());
    assert_eq!(files["reported"], serde_json::json!(["a.rs"]));
    assert_eq!(files["unattributed"], serde_json::json!(["notes.md"]));
    assert_eq!(files["comparison"], "complete");
    family.close();
}

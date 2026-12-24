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
fn a_store_from_the_version_before_keeps_its_tasks_and_takes_work() {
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
        .execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [(super::super::schema::SCHEMA_VERSION - 1).to_string()],
        )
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

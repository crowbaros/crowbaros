use super::desktop::task;
use super::*;
use crate::store::{ReviewFolder, ReviewGroup, ReviewPlan};
use crowbar_protocol::lever::{ReviewTools, TaskReport};

fn give(store: &Store, child: &str) -> String {
    let mut request: ReviewGroup = task().into();
    request.key = child.into();
    let plan = ReviewPlan::Launch {
        tools: ReviewTools::FilesOnly,
        child: child.into(),
        name: "Example".into(),
        continuation_key: None,
    };
    let folder = ReviewFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    };
    let (_, tasks) = store.begin_review(&request, &folder, &[plan], true, 12).unwrap();
    tasks[0].id.clone()
}

fn finish(store: &Store, child: &str) {
    store.finish_turn(child, 1, &TurnState::Done, None, 13).unwrap();
    let ended = store.finish_task(child, 1, 13).unwrap().unwrap();
    if child == "reported" {
        let mut ready = ended.ready.unwrap();
        ready.tasks.push(ended.assignment.1.id);
        store.begin_result_turn(&ready, "Results", 14).unwrap();
        store.finish_turn("parent", 2, &TurnState::Done, None, 15).unwrap();
    }
}

#[test]
fn a_store_from_before_notices_keeps_its_groups_together_and_announces_none_of_them() {
    let store = store_in_temp("returns-upgrade");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    store.finish_turn("parent", 1, &TurnState::Done, None, 5).unwrap();
    let reported = give(&store, "reported");
    let waiting = give(&store, "waiting");
    finish(&store, "reported");
    finish(&store, "waiting");
    store.close().unwrap();
    let earlier = rusqlite::Connection::open(&path).unwrap();
    earlier
        .execute_batch(
            "ALTER TABLE tasks DROP COLUMN return_turn; ALTER TABLE tasks DROP COLUMN read_turn;
             ALTER TABLE tasks DROP COLUMN notice_turn; ALTER TABLE task_groups DROP COLUMN report;
             ALTER TABLE notes DROP COLUMN at; ALTER TABLE notes DROP COLUMN activity_seq;
             UPDATE meta SET value='65' WHERE key='schema_version';",
        )
        .unwrap();
    drop(earlier);
    for now in [20, 21] {
        let store = Store::open(&path, now).unwrap();
        assert!(store.parents_to_tell().unwrap().is_empty());
        let tasks = store.task_history("parent", None).unwrap().tasks;
        assert_eq!(tasks.len(), 2);
        assert!(tasks.iter().all(|task| task.report == TaskReport::Group));
        let turn = |id: &str| {
            let task = tasks.iter().find(|task| task.id == id).unwrap();
            let child = &task.child.as_ref().unwrap().thread;
            store.review_evidence(child, task, None).unwrap().unwrap().return_turn
        };
        assert_eq!((turn(&reported), turn(&waiting)), (Some(2), None));
        store.close().unwrap();
    }
    let store = Store::open(&path, 22).unwrap();
    give(&store, "later");
    finish(&store, "later");
    assert_eq!(store.parents_to_tell().unwrap(), ["parent"]);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

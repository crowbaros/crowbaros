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
             ALTER TABLE task_groups DROP COLUMN on_hold;
             ALTER TABLE notes DROP COLUMN at; ALTER TABLE notes DROP COLUMN activity_seq;
             UPDATE meta SET value='65' WHERE key='schema_version';",
        )
        .unwrap();
    drop(earlier);
    for now in [20, 21] {
        let store = Store::open(&path, now).unwrap();
        assert!(store.untold_tasks("parent").unwrap().is_empty());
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
    assert_eq!(store.untold_tasks("parent").unwrap().len(), 1);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn give_both(store: &Store, report: &TaskReport) -> [String; 2] {
    let mut request: ReviewGroup = task().into();
    request.report = report.clone();
    request.assignments.extend(ReviewGroup::from(task()).assignments);
    let plans = ["chosen", "other"].map(|child| ReviewPlan::Launch {
        tools: ReviewTools::FilesOnly,
        child: child.into(),
        name: "Example".into(),
        continuation_key: None,
    });
    let folder = ReviewFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    };
    let (_, tasks) = store.begin_review(&request, &folder, &plans, true, 12).unwrap();
    [tasks[0].id.clone(), tasks[1].id.clone()]
}

fn end(store: &Store, child: &str, state: &TurnState) -> Option<crate::store::ReviewReturn> {
    store.finish_turn(child, 1, state, None, 13).unwrap();
    let ended = store.finish_task(child, 1, 13).unwrap().unwrap();
    ended.ready.map(|mut ready| {
        ready.tasks.push(ended.assignment.1.id);
        ready
    })
}

fn report(store: &Store, ready: &crate::store::ReviewReturn) -> u64 {
    let turn = store.begin_result_turn(ready, "Results", 14).unwrap();
    store.finish_turn("parent", turn, &TurnState::Done, None, 15).unwrap();
    turn
}

fn stands(store: &Store, turn: u64) -> bool {
    !store.standing_choices("parent", turn).unwrap().is_empty()
}

fn in_parent(name: &str, check: impl FnOnce(&Store)) {
    let store = store_in_temp(name);
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    store.finish_turn("parent", 1, &TurnState::Done, None, 5).unwrap();
    check(&store);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_target_the_person_chose_stands_until_the_last_turn_that_hears_from_its_group() {
    for choice in [TaskReport::Each, TaskReport::Group] {
        in_parent("choice-read", |store| {
            let [chosen, _] = give_both(store, &choice);
            end(store, "chosen", &TurnState::Failed);
            store.result_read("parent", &chosen, 1).unwrap();
            assert!(stands(store, 1) && stands(store, 2));
            let turn = report(store, &end(store, "other", &TurnState::Done).unwrap());
            assert!(stands(store, turn), "{choice:?}");
            assert!(!stands(store, turn + 1), "{choice:?}");
        });
        in_parent("choice-read-all", |store| {
            let both = give_both(store, &choice);
            end(store, "chosen", &TurnState::Failed);
            end(store, "other", &TurnState::Done);
            for task in &both {
                store.result_read("parent", task, 2).unwrap();
            }
            assert!(stands(store, 2) && !stands(store, 3), "{choice:?}");
        });
    }
    in_parent("choice-reported", |store| {
        give_both(store, &TaskReport::Each);
        let first = report(store, &end(store, "chosen", &TurnState::Failed).unwrap());
        assert!(stands(store, first) && stands(store, first + 1));
        let last = report(store, &end(store, "other", &TurnState::Done).unwrap());
        assert_eq!(last, first + 1);
        assert!(stands(store, last) && !stands(store, last + 1));
    });
}

#[test]
fn an_interrupted_task_keeps_its_choice_and_only_its_own_report_waits_for_the_person() {
    for choice in [TaskReport::Each, TaskReport::Group] {
        in_parent("choice-interrupted", |store| {
            give_both(store, &choice);
            assert!(end(store, "chosen", &TurnState::Interrupted).is_none());
            let each = choice == TaskReport::Each;
            let progress = store.task_progress("parent", "/tmp").unwrap();
            let suppressed: Vec<_> = progress.iter().map(|task| task.report_suppressed).collect();
            assert_eq!(suppressed, [true, !each]);
            assert_eq!(stands(store, 2), each);
            let ready = end(store, "other", &TurnState::Done);
            assert_eq!(ready.is_some(), each);
            if let Some(ready) = ready {
                assert!(stands(store, 2));
                let turn = report(store, &ready);
                assert!(stands(store, turn) && !stands(store, turn + 1));
            }
        });
    }
}

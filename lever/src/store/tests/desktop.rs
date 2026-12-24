use super::*;
use crowbar_protocol::lever::{DelegateAccess, ReviewRequest, ReviewTools, TaskKind};
use rusqlite::Connection;

pub(super) fn task() -> ReviewRequest {
    ReviewRequest {
        tools: None,
        thread: "parent".into(),
        turn: 1,
        key: "work".into(),
        instance: "work".into(),
        model: "example".into(),
        effort: "high".into(),
        brief: "Open Calculator and check the sum.".into(),
        done_when: None,
        stop_when: None,
    }
}

pub(super) fn launch(store: &Store, request: &ReviewGroup, child: &str) -> String {
    let folder = ReviewFolder {
        cwd: "/tmp".into(),
        identity: "1:2".into(),
    };
    let launch = ReviewPlan::Launch {
        tools: crowbar_protocol::lever::ReviewTools::Commands,
        child: child.into(),
        name: "Example".into(),
        continuation_key: Some("store".into()),
    };
    let (_, tasks) = store.begin_review(request, &folder, &[launch], true, 12).unwrap();
    tasks[0].id.clone()
}

pub(super) fn saved_desktop(store: &Store, child: &str) -> String {
    let mut request: ReviewGroup = task().into();
    request.key = child.into();
    let id = launch(store, &request, child);
    let change = "UPDATE task_groups SET kind='desktop' WHERE id=(SELECT group_id FROM tasks WHERE child_thread=?1)";
    assert_eq!(store.conn.execute(change, [child]).unwrap(), 1);
    id
}

#[test]
fn a_saved_desktop_task_opens_only_as_a_read_only_session_whatever_was_saved_of_its_tools() {
    for (tools, named) in [
        (
            "UPDATE threads SET review_tools='commands' WHERE id=?1",
            Some(ReviewTools::Commands),
        ),
        ("UPDATE threads SET review_tools=NULL WHERE id=?1", None),
    ] {
        for promoted in [false, true] {
            let store = store_in_temp("desktop");
            let path = store.path().to_owned();
            begin_thread(&store, "parent", "Calculate");
            let id = saved_desktop(&store, "child");
            store.finish_turn("child", 1, &TurnState::Done, None, 24).unwrap();
            store.finish_task("child", 1, 24).unwrap();
            if promoted {
                assert!(!store.promote("child", &id).unwrap().is_empty());
            }
            store.close().unwrap();
            let earlier = Connection::open(&path).unwrap();
            earlier.execute_batch(super::limits::BEFORE_LIMITS).unwrap();
            earlier.execute(tools, ["child"]).unwrap();
            drop(earlier);
            let store = Store::open(&path, 20).unwrap();
            let session = store.review_session("child", "work").unwrap().unwrap();
            assert_eq!((session.tools, session.collaborate), (named, false));
            assert!(store.work_link("child").unwrap().is_none());
            let parent = store.task_parent("child").unwrap().unwrap();
            assert_eq!((parent.kind, parent.independent), (TaskKind::Desktop, promoted));
            let (_, task) = store.task_for_child("child").unwrap().unwrap();
            let access = named.map_or(DelegateAccess::ReadOnly, DelegateAccess::from);
            assert_eq!((parent.access, task.access), (access, access));
            store.close().unwrap();
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }
}

#[test]
fn an_upgrade_keeps_the_kind_of_each_saved_task_and_what_it_may_do() {
    for from in [49, 50, 51, 52] {
        let store = store_in_temp(&format!("desktop-upgrade-{from}"));
        let path = store.path().to_owned();
        begin_thread(&store, "parent", "Check");
        let kinds: &[&str] = if from < 52 {
            &["review", "research"]
        } else {
            &["review", "research", "desktop"]
        };
        for &kind in kinds {
            if kind == "desktop" {
                saved_desktop(&store, kind);
                continue;
            }
            let mut request: ReviewGroup = task().into();
            request.key = kind.into();
            if kind == "research" {
                request.assignment = AssignmentKind::Research(Research::default());
            }
            launch(&store, &request, kind);
        }
        store.close().unwrap();
        let legacy = Connection::open(&path).unwrap();
        legacy.execute_batch(super::limits::BEFORE_LIMITS).unwrap();
        let allowed = kinds
            .iter()
            .map(|kind| format!("'{kind}'"))
            .collect::<Vec<_>>()
            .join(",");
        legacy
            .execute_batch(&format!(
                "ALTER TABLE task_groups DROP COLUMN kind;
                 ALTER TABLE task_groups ADD COLUMN kind TEXT NOT NULL DEFAULT 'review' CHECK(kind IN ({allowed}));
                 UPDATE task_groups SET kind=caller_key;"
            ))
            .unwrap();
        legacy
            .execute(
                "UPDATE meta SET value=?1 WHERE key='schema_version'",
                [from.to_string()],
            )
            .unwrap();
        drop(legacy);
        let store = Store::open(&path, 20).unwrap();
        for &kind in kinds {
            assert_eq!(store.task_parent(kind).unwrap().unwrap().kind.as_str(), kind);
            assert!(store.review_session(kind, "work").unwrap().is_some(), "{from} {kind}");
        }
        store.close().unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

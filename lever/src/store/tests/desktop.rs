use super::*;
use crowbar_protocol::lever::{ReviewRequest, TaskKind};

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

#[test]
fn only_an_attached_live_desktop_assignment_owns_a_workspace() {
    let store = store_in_temp("desktop");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Calculate");
    let request = ReviewGroup::desktop(task());
    let id = launch(&store, &request, "child");
    assert_eq!(store.desktop_assignment("parent").unwrap(), None);
    assert_eq!(store.task_parent("child").unwrap().unwrap().kind, TaskKind::Desktop);
    assert!(store.prior_review(&request).unwrap().unwrap().1);
    assert!(!store.prior_review(&task().into()).unwrap().unwrap().1);
    let mut research: ReviewGroup = task().into();
    research.assignment = AssignmentKind::Research(Research {
        context: None,
        reuse_child: None,
        ..Research::default()
    });
    assert!(!store.prior_review(&research).unwrap().unwrap().1);
    for change in [
        "UPDATE task_groups SET kind='review'",
        "UPDATE task_groups SET kind='research'",
        "UPDATE turns SET origin='review' WHERE thread_id='child'",
        "UPDATE turns SET review_admission=NULL WHERE thread_id='child'",
        "UPDATE turns SET state='stopped' WHERE thread_id='child'",
        "UPDATE tasks SET stop_scope='task'",
        "UPDATE tasks SET stop_scope='thread'",
        "UPDATE task_groups SET stopped=1,delivery='suppressed'",
        "UPDATE threads SET waits_stopped=1 WHERE id='parent'",
        "UPDATE threads SET archived=1 WHERE id='child'",
        "UPDATE threads SET cwd='/other' WHERE id='parent'",
        "UPDATE threads SET mode='unrestricted' WHERE id='child'",
        "UPDATE threads SET harness_instance='other' WHERE id='child'",
    ] {
        assert_eq!(store.desktop_assignment("child").unwrap(), Some(("parent".into(), 1)));
        store.conn.execute_batch("SAVEPOINT edit").unwrap();
        store.conn.execute_batch(change).unwrap();
        assert_eq!(store.desktop_assignment("child").unwrap(), None, "{change}");
        store.conn.execute_batch("ROLLBACK TO edit; RELEASE edit").unwrap();
    }
    assert!(!store.promote("child", &id).unwrap().is_empty());
    assert_eq!(store.desktop_assignment("child").unwrap(), None);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn a_store_takes_desktop_tasks_after_an_upgrade(from: u32) {
    let store = store_in_temp(&format!("desktop-upgrade-{from}"));
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    for kind in ["review", "research"] {
        let mut request: ReviewGroup = task().into();
        request.key = kind.into();
        if kind == "research" {
            request.assignment = AssignmentKind::Research(Research {
                context: None,
                reuse_child: None,
                ..Research::default()
            });
        }
        launch(&store, &request, kind);
        assert_eq!(store.desktop_assignment(kind).unwrap(), None);
    }
    store.close().unwrap();
    let legacy = Connection::open(&path).unwrap();
    legacy
        .execute_batch(
            "ALTER TABLE task_groups DROP COLUMN kind;
         ALTER TABLE task_groups ADD COLUMN kind TEXT NOT NULL DEFAULT 'review' CHECK(kind IN ('review','research'));
         UPDATE task_groups SET kind=caller_key;
",
        )
        .unwrap();
    legacy
        .execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [from.to_string()],
        )
        .unwrap();
    drop(legacy);
    let store = Store::open(&path, 20).unwrap();
    for kind in ["review", "research"] {
        assert_eq!(store.task_parent(kind).unwrap().unwrap().kind.as_str(), kind);
    }
    launch(&store, &ReviewGroup::desktop(task()), "desktop");
    assert_eq!(store.desktop_assignment("desktop").unwrap(), Some(("parent".into(), 1)));
    store.finish_turn("desktop", 1, &TurnState::Done, None, 24).unwrap();
    assert_eq!(store.desktop_assignment("desktop").unwrap(), None);
    store.finish_task("desktop", 1, 24).unwrap();
    store.begin_turn("desktop", None, "Follow up", None, None, 25).unwrap();
    assert_eq!(store.desktop_assignment("desktop").unwrap(), None);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn older_records_keep_their_kind_and_only_a_new_desktop_assignment_can_start_a_workspace() {
    for from in [49, 50, 51] {
        a_store_takes_desktop_tasks_after_an_upgrade(from);
    }
}

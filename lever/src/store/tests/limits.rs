use super::*;
use crowbar_protocol::lever::{DelegateAccess, DelegateRequest, RecoveryAction, RecoveryState};
use rusqlite::Connection;

struct Saved {
    kind: &'static str,
    tools: Option<&'static str>,
    mode: &'static str,
    limited_to: DelegateAccess,
}

const SAVED: [Saved; 8] = [
    saved("review", Some("files-only"), DelegateAccess::FilesOnly),
    saved("review", None, DelegateAccess::ReadOnly),
    saved(
        "research",
        Some("commands-with-scratch"),
        DelegateAccess::CommandsWithScratch,
    ),
    saved("research", None, DelegateAccess::ReadOnly),
    saved("desktop", Some("commands"), DelegateAccess::Commands),
    saved("desktop", None, DelegateAccess::ReadOnly),
    Saved {
        mode: "full-access",
        ..saved("work", None, DelegateAccess::Parent)
    },
    saved("work", None, DelegateAccess::Parent),
];

const fn saved(kind: &'static str, tools: Option<&'static str>, limited_to: DelegateAccess) -> Saved {
    Saved {
        kind,
        tools,
        mode: "read-only+never",
        limited_to,
    }
}

const STANDINGS: [&str; 3] = ["interrupted", "done", "independent"];

const WITH_KINDS: &str = "
    ALTER TABLE threads ADD COLUMN review_tools TEXT;
    ALTER TABLE task_groups ADD COLUMN kind TEXT NOT NULL DEFAULT 'review'
        CHECK(kind IN ('review','research','desktop','work'));
    ALTER TABLE promotions ADD COLUMN kind TEXT NOT NULL DEFAULT 'review';
    UPDATE threads SET review_tools=(SELECT nullif(nullif(limited_to,'parent'),'read-only') FROM tasks
        WHERE child_thread=threads.id ORDER BY child_turn DESC LIMIT 1);
    UPDATE task_groups SET kind=CASE
        WHEN EXISTS (SELECT 1 FROM tasks WHERE group_id=task_groups.id AND limited_to='parent') THEN 'work'
        WHEN EXISTS (SELECT 1 FROM task_discussions WHERE group_id=task_groups.id) THEN 'research'
        ELSE 'review' END;
    UPDATE promotions SET kind=(SELECT g.kind FROM task_groups g WHERE g.id=promotions.group_id);";

const WITHOUT_LIMITS: &str = "
    UPDATE turns SET origin=(SELECT g.kind FROM task_groups g JOIN tasks t ON t.group_id=g.id
        WHERE t.child_thread=turns.thread_id AND t.child_turn=turns.turn_number) WHERE origin='assignment';
    DROP INDEX tasks_with_parent_access;
    ALTER TABLE tasks DROP COLUMN limited_to;
    ALTER TABLE promotions DROP COLUMN limited_to;";

pub(super) fn before_limits(store: &Connection) {
    store.execute_batch(WITH_KINDS).unwrap();
    store.execute_batch(WITHOUT_LIMITS).unwrap();
}

pub(super) fn was(store: &Connection, child: &str, kind: &str) {
    for (count, change) in [
        (
            1,
            "UPDATE task_groups SET kind=?2 WHERE id=(SELECT group_id FROM tasks WHERE child_thread=?1)",
        ),
        (
            1,
            "UPDATE turns SET origin=?2 WHERE thread_id=?1 AND origin IN ('review','research','desktop','work')",
        ),
        (0, "UPDATE promotions SET kind=?2 WHERE child_thread=?1"),
    ] {
        assert!(store.execute(change, [child, kind]).unwrap() >= count, "{child} {kind}");
    }
}

pub(super) const BEFORE_EACH_RESULT: &str = "
    ALTER TABLE task_groups DROP COLUMN report; ALTER TABLE task_groups DROP COLUMN on_hold;
    ALTER TABLE task_groups DROP COLUMN heard_turn; ALTER TABLE tasks DROP COLUMN return_turn;
    ALTER TABLE tasks DROP COLUMN read_turn; ALTER TABLE tasks DROP COLUMN notice_turn;";

pub(super) fn task() -> ReviewGroup {
    let request: DelegateRequest = serde_json::from_value(serde_json::json!({
        "thread":"parent","turn":1,"key":"work","assignments":[{
            "instance":"work","model":"example","effort":"high","brief":"Check the sum.","access":"commands"}]
    }))
    .unwrap();
    request.into()
}

pub(super) fn launch(store: &Store, request: &ReviewGroup, child: &str) -> String {
    let plan = limited(child, DelegateAccess::Commands);
    let (_, tasks) = store.begin_review(request, &folder(), &[plan], true, 12).unwrap();
    tasks[0].id.clone()
}

fn folder() -> ReviewFolder {
    ReviewFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    }
}

pub(super) fn limited(child: &str, access: DelegateAccess) -> ReviewPlan {
    ReviewPlan::Limited {
        access,
        child: child.into(),
        name: "Example".into(),
        continuation_key: Some("store".into()),
        session_id: None,
    }
}

pub(super) fn ordinary(child: &str, mode: &str) -> ReviewPlan {
    ReviewPlan::Parent {
        child: child.into(),
        name: "Example".into(),
        mode: mode.into(),
        own_mode: mode.into(),
        session_id: None,
    }
}

fn give(store: &Store, saved: &Saved, parent: &str, child: &str) -> String {
    let mut request = task();
    request.thread = parent.into();
    request.messages = saved.kind == "research";
    let plan = if saved.kind == "work" {
        ordinary(child, saved.mode)
    } else {
        limited(child, DelegateAccess::Commands)
    };
    let (_, tasks) = store.begin_review(&request, &folder(), &[plan], true, 12).unwrap();
    tasks[0].id.clone()
}

fn column(store: &Store, query: &str, id: &str) -> String {
    store.conn.query_row(query, [id], |row| row.get(0)).unwrap()
}

fn check_session(store: &Store, child: &str, limited_to: DelegateAccess, collaborate: bool, independent: bool) {
    let session = store.review_session(child, "work").unwrap();
    assert_eq!(
        session.map(|session| (session.access, session.collaborate)),
        limited_to.limited().then_some((limited_to, collaborate)),
        "{child}"
    );
    let held = store.work_link(child).unwrap().is_some();
    assert_eq!(held, !limited_to.limited() && !independent, "{child}");
    let parent = store.task_parent(child).unwrap().unwrap();
    assert_eq!(
        (parent.access, parent.independent),
        (limited_to, independent),
        "{child}"
    );
}

fn kinds_at(version: u32) -> Vec<&'static str> {
    [("review", 0), ("research", 20), ("desktop", 52), ("work", 62)]
        .into_iter()
        .filter(|(_, since)| *since <= version)
        .map(|(kind, _)| kind)
        .collect()
}

fn rewind(path: &std::path::Path, version: u32, children: &[(&Saved, &str, String, String, String)]) {
    let earlier = Connection::open(path).unwrap();
    before_limits(&earlier);
    let kinds = kinds_at(version).join("','");
    earlier
        .execute_batch(&format!(
            "ALTER TABLE task_groups DROP COLUMN kind;
             ALTER TABLE task_groups ADD COLUMN kind TEXT NOT NULL DEFAULT 'review' CHECK(kind IN ('{kinds}'));"
        ))
        .unwrap();
    for (saved, _, _, child, _) in children {
        was(&earlier, child, saved.kind);
        earlier
            .execute(
                "UPDATE threads SET review_tools=?1 WHERE id=?2",
                params![saved.tools, child],
            )
            .unwrap();
    }
    if version < 67 {
        earlier.execute_batch(BEFORE_EACH_RESULT).unwrap();
    }
    if version < 63 {
        earlier.execute_batch(super::work::BEFORE_OVERLAPS).unwrap();
    }
    if version < 50 {
        earlier
            .execute_batch("ALTER TABLE threads DROP COLUMN review_tools;")
            .unwrap();
    }
    if version < 24 {
        earlier.execute_batch("DROP TABLE promotions;").unwrap();
    }
    earlier
        .execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [version.to_string()],
        )
        .unwrap();
}

fn no_kind_is_left(store: &Store) {
    for (table, column) in [
        ("task_groups", "kind"),
        ("promotions", "kind"),
        ("threads", "review_tools"),
    ] {
        let found: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
                [table, column],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!found, "{table}.{column}");
    }
}

#[test]
fn an_upgrade_keeps_what_each_saved_child_may_do_and_what_it_found() {
    for from in [20, 22, 24, 49, 50, 51, 52, 61, 62, 66, 67] {
        let store = store_in_temp(&format!("limits-{from}"));
        let path = store.path().to_owned();
        let known = kinds_at(from);
        let mut children = Vec::new();
        for (index, saved) in SAVED
            .iter()
            .enumerate()
            .filter(|(_, saved)| known.contains(&saved.kind))
        {
            for standing in STANDINGS {
                if from < 24 && standing == "independent" {
                    continue;
                }
                let child = format!("{}-{index}-{standing}", saved.kind);
                let parent = format!("parent-of-{child}");
                begin_thread(&store, &parent, "Check");
                let id = give(&store, saved, &parent, &child);
                if standing != "interrupted" {
                    store
                        .conn
                        .execute("UPDATE turns SET answer='Found it' WHERE thread_id=?1", [&child])
                        .unwrap();
                    store.finish_turn(&child, 1, &TurnState::Done, None, 24).unwrap();
                    store.finish_task(&child, 1, 24).unwrap();
                }
                if standing == "independent" {
                    assert!(!store.promote(&child, &id).unwrap().is_empty());
                }
                store
                    .create_turn(
                        &parent,
                        "Research results for turn 1.",
                        None,
                        Some(TurnOrigin::TaskResult),
                        25,
                    )
                    .unwrap();
                children.push((saved, standing, parent, child, id));
            }
        }
        store.close().unwrap();
        rewind(&path, from, &children);
        for now in [30, 40] {
            let store = Store::open(&path, now).unwrap();
            no_kind_is_left(&store);
            for (saved, standing, parent, child, id) in &children {
                let independent = *standing == "independent";
                let limited_to = if saved.limited_to.limited() && from < 50 {
                    DelegateAccess::ReadOnly
                } else {
                    saved.limited_to
                };
                check_session(&store, child, limited_to, saved.kind == "research", independent);
                let turn =
                    "SELECT origin||' '||message FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1";
                assert!(column(&store, turn, child).starts_with("assignment "), "{from} {child}");
                assert_eq!(
                    column(&store, turn, parent),
                    "task-result Research results for turn 1.",
                    "{from} {child}"
                );
                let (_, task) = store.task_for_child(child).unwrap().unwrap();
                assert_eq!((task.access, task.mode.as_str()), (limited_to, saved.mode));
                let recovery = task.recovery.map(|recovery| recovery.state);
                if *standing == "interrupted" {
                    let expected = if limited_to.limited() {
                        RecoveryState::Unsent
                    } else {
                        RecoveryState::Held
                    };
                    assert_eq!(recovery, Some(expected), "{from} {child}");
                } else {
                    let page = TaskResultPage {
                        task: id.clone(),
                        offset: 0,
                    };
                    let result = store.task_result(parent, &page).unwrap().unwrap();
                    assert_eq!(result.answer.as_deref(), Some("Found it"), "{from} {child}");
                    assert!(!matches!(
                        recovery,
                        Some(RecoveryState::Unsent | RecoveryState::Uncertain)
                    ));
                }
            }
            store.close().unwrap();
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn an_earlier_child_that_named_no_tools_is_named_by_what_its_harness_opens() {
    let store = store_in_temp("limits-named");
    for (child, instance, access) in [
        ("one", "work", "read-only"),
        ("two", "work", "files-only"),
        ("three", "work", "parent"),
        ("four", "other", "read-only"),
    ] {
        begin_thread(&store, &format!("parent-of-{child}"), "Check");
        let mut request = task();
        request.thread = format!("parent-of-{child}");
        request.assignments[0].instance = instance.into();
        let id = launch(&store, &request, child);
        store
            .conn
            .execute("UPDATE tasks SET limited_to=?1 WHERE id=?2", [access, &id])
            .unwrap();
        if child == "one" {
            store.finish_turn(child, 1, &TurnState::Done, None, 13).unwrap();
            store.finish_task(child, 1, 13).unwrap();
            assert!(!store.promote(child, &id).unwrap().is_empty());
        }
    }
    store.name_saved_limits("work", DelegateAccess::Commands).unwrap();
    for (child, instance, access) in [
        ("one", "work", DelegateAccess::Commands),
        ("two", "work", DelegateAccess::FilesOnly),
        ("three", "work", DelegateAccess::Parent),
        ("four", "other", DelegateAccess::ReadOnly),
    ] {
        assert_eq!(store.task_parent(child).unwrap().unwrap().access, access, "{child}");
        assert_eq!(
            store.task_for_child(child).unwrap().unwrap().1.access,
            access,
            "{child}"
        );
        let session = store.review_session(child, instance).unwrap();
        assert_eq!(
            session.map(|session| session.access),
            access.limited().then_some(access),
            "{child}"
        );
    }
}

fn open_in(standing: &str, store: &Store, child: &str, id: &str) {
    if standing == "attached" {
        return;
    }
    assert!(!store.promote(child, id).unwrap().is_empty());
    if standing == "parent deleted" {
        store.delete_thread("parent", 20).unwrap();
    }
}

#[test]
fn what_a_child_is_limited_to_decides_its_session_its_parents_hold_and_whether_it_is_sent_again() {
    for access in DelegateAccess::ALL {
        for standing in ["attached", "independent", "parent deleted"] {
            let store = store_in_temp("limits-table");
            begin_thread(&store, "parent", "Check");
            let plan = if access.limited() {
                limited("child", access)
            } else {
                ordinary("child", "read-only+never")
            };
            let request = task();
            let (_, tasks) = store.begin_review(&request, &folder(), &[plan], true, 12).unwrap();
            store
                .conn
                .execute("UPDATE tasks SET limited_to=?1", [access.id()])
                .unwrap();
            open_in(standing, &store, "child", &tasks[0].id);
            check_session(&store, "child", access, false, standing != "attached");
            store
                .finish_turn("child", 1, &TurnState::Interrupted, None, 21)
                .unwrap();
            if standing == "parent deleted" {
                assert!(store.task_for_child("child").unwrap().is_none());
                continue;
            }
            store.finish_task("child", 1, 21).unwrap();
            let task = store.task_for_child("child").unwrap().unwrap().1;
            assert_eq!(
                RecoveryAction::for_task(&task).is_some(),
                access.limited() && standing == "attached",
                "{access:?} {standing}"
            );
        }
    }
}

#[test]
fn an_unknown_saved_limit_opens_no_session() {
    let store = store_in_temp("limits-unknown");
    begin_thread(&store, "parent", "Check");
    let request = task();
    let plan = limited("child", DelegateAccess::FilesOnly);
    store.begin_review(&request, &folder(), &[plan], true, 12).unwrap();
    let change = "UPDATE tasks SET limited_to='a-later-word'";
    assert!(store.conn.execute(change, []).is_err());
    store
        .conn
        .execute_batch(&format!("PRAGMA ignore_check_constraints=1; {change};"))
        .unwrap();
    assert!(store.review_session("child", "work").is_err());
    assert!(store.work_link("child").unwrap().is_none());
}

#[test]
fn a_group_with_both_accesses_keeps_each_ones_own_after_every_start() {
    let store = store_in_temp("limits-mixed");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    let mut request = task();
    request.assignments.extend(task().assignments);
    let plans = [
        ordinary("ordinary", "full-access"),
        limited("limited", DelegateAccess::FilesOnly),
    ];
    store.begin_review(&request, &folder(), &plans, true, 12).unwrap();
    let check = |store: &Store| {
        check_session(store, "ordinary", DelegateAccess::Parent, false, false);
        check_session(store, "limited", DelegateAccess::FilesOnly, false, false);
    };
    check(&store);
    store.close().unwrap();
    Connection::open(&path).unwrap().execute_batch(WITH_KINDS).unwrap();
    for now in [30, 40] {
        let store = Store::open(&path, now).unwrap();
        no_kind_is_left(&store);
        check(&store);
        let offered = |child: &str| {
            let task = store.task_for_child(child).unwrap().unwrap().1;
            RecoveryAction::for_task(&task).is_some()
        };
        assert_eq!((offered("ordinary"), offered("limited")), (false, true));
        store.close().unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_target_that_stands_with_two_accesses_keeps_the_lower_one() {
    for (one, two, lower) in [
        ("parent", "commands", DelegateAccess::Commands),
        ("files-only", "commands-with-scratch", DelegateAccess::FilesOnly),
        ("read-only", "parent", DelegateAccess::ReadOnly),
    ] {
        let store = store_in_temp("limits-standing");
        begin_thread(&store, "parent", "Check");
        for (child, access) in [("one", one), ("two", two)] {
            let mut request = task();
            request.key = child.into();
            let plan = limited(child, DelegateAccess::Commands);
            store.begin_review(&request, &folder(), &[plan], true, 12).unwrap();
            store.finish_turn(child, 1, &TurnState::Failed, None, 13).unwrap();
            store.finish_task(child, 1, 13).unwrap();
            store
                .conn
                .execute("UPDATE tasks SET limited_to=?1 WHERE child_thread=?2", [access, child])
                .unwrap();
        }
        let chosen = store.standing_choices("parent", 1).unwrap();
        let found: Vec<_> = chosen.iter().map(|(_, target)| target.access).collect();
        assert_eq!(found, [lower; 2], "{one} {two}");
    }
}

#[test]
fn a_refused_member_keeps_the_access_it_asked_for() {
    let store = store_in_temp("limits-refused");
    begin_thread(&store, "parent", "Check");
    let mut request = task();
    let mut plans = vec![limited("child", DelegateAccess::Commands)];
    for access in [DelegateAccess::Parent, DelegateAccess::FilesOnly] {
        request.assignments.extend(task().assignments);
        plans.push(ReviewPlan::Refused {
            access,
            reason: "Not here.".into(),
        });
    }
    let (receipt, tasks) = store.begin_review(&request, &folder(), &plans, true, 12).unwrap();
    let access: Vec<_> = tasks.iter().map(|task| task.access).collect();
    assert_eq!(
        access,
        [
            DelegateAccess::Commands,
            DelegateAccess::Parent,
            DelegateAccess::FilesOnly
        ]
    );
    let saved = serde_json::json!(receipt);
    for refused in [1, 2] {
        assert!(tasks[refused].child.is_none());
        assert_eq!(saved["tasks"][refused]["refusal"], "Not here.");
    }
    assert!(store.work_link("child").unwrap().is_none());
}

#[test]
fn a_key_repeats_a_request_only_when_every_option_is_the_same() {
    let store = store_in_temp("limits-options");
    begin_thread(&store, "parent", "Check");
    let group = || {
        let mut group = task();
        group.assignments.extend(task().assignments);
        group
    };
    let plans = [
        limited("one", DelegateAccess::Commands),
        limited("two", DelegateAccess::Commands),
    ];
    store.begin_review(&group(), &folder(), &plans, true, 12).unwrap();
    let same = |group: &ReviewGroup| store.prior_review(group).unwrap().unwrap().1;
    assert!(same(&group()));
    fn some() -> Option<String> {
        Some("changed".into())
    }
    type Change = fn(&mut ReviewGroup);
    let changes: [(&str, Change); 17] = [
        ("purpose", |group| group.purpose = some()),
        ("messages", |group| group.messages = true),
        ("earlier turns", |group| group.earlier_turns = true),
        ("report", |group| {
            group.report = crowbar_protocol::lever::TaskReport::Group;
        }),
        ("fewer", |group| group.assignments.truncate(1)),
        ("harness", |group| group.assignments[1].instance = "changed".into()),
        ("model", |group| group.assignments[1].model = "changed".into()),
        ("effort", |group| group.assignments[1].effort = "changed".into()),
        ("its purpose", |group| group.assignments[1].purpose = some()),
        ("brief", |group| group.assignments[1].brief = "changed".into()),
        ("access", |group| {
            group.assignments[1].access = Some(DelegateAccess::Parent);
        }),
        ("no access", |group| group.assignments[1].access = None),
        ("child", |group| group.assignments[1].continue_child = some()),
        ("context", |group| group.assignments[1].context = some()),
        ("files", |group| group.assignments[1].files = vec!["changed".into()]),
        ("done when", |group| group.assignments[1].done_when = some()),
        ("stop when", |group| group.assignments[1].stop_when = some()),
    ];
    for (name, change) in changes {
        let mut other = group();
        change(&mut other);
        assert!(!same(&other), "{name}");
    }
}

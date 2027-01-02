use super::*;
use crowbar_protocol::lever::{DelegateAccess, DelegateRequest, RecoveryAction};

pub(super) fn task() -> DelegateGroup {
    let request: DelegateRequest = serde_json::from_value(serde_json::json!({
        "thread":"parent","turn":1,"key":"work","assignments":[{
            "instance":"work","model":"example","effort":"high","brief":"Check the sum.","access":"commands"}]
    }))
    .unwrap();
    request.into()
}

pub(super) fn launch(store: &Store, request: &DelegateGroup, child: &str) -> String {
    let plan = limited(child, DelegateAccess::Commands);
    let (_, tasks) = store
        .begin_group(request, &folder(), &[plan], admission(true, 12))
        .unwrap();
    tasks[0].id.clone()
}

fn folder() -> CheckedFolder {
    CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    }
}

pub(super) fn limited(child: &str, access: DelegateAccess) -> DelegatePlan {
    DelegatePlan::Limited {
        tools: crate::store::DelegateTools::None,
        why: None,
        access,
        child: child.into(),
        name: "Example".into(),
        continuation_key: Some("store".into()),
        session_id: None,
    }
}

pub(super) fn ordinary(child: &str, mode: &str) -> DelegatePlan {
    DelegatePlan::Parent {
        why: None,
        child: child.into(),
        name: "Example".into(),
        mode: mode.into(),
        own_mode: mode.into(),
        session_id: None,
        copy: None,
    }
}

fn check_session(store: &Store, child: &str, limited_to: DelegateAccess, collaborate: bool, independent: bool) {
    let session = store.limited_session(child, "work").unwrap();
    assert_eq!(
        session.map(|session| (session.access, session.collaborate)),
        limited_to.limited().then_some((limited_to, collaborate)),
        "{child}"
    );
    let held = store.delegate_link(child).unwrap().is_some();
    assert_eq!(held, !limited_to.limited() && !independent, "{child}");
    let parent = store.task_parent(child).unwrap().unwrap();
    assert_eq!(
        (parent.access, parent.independent),
        (limited_to, independent),
        "{child}"
    );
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
            let (_, tasks) = store
                .begin_group(&request, &folder(), &[plan], admission(true, 12))
                .unwrap();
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
    store
        .begin_group(&request, &folder(), &[plan], admission(true, 12))
        .unwrap();
    let change = "UPDATE tasks SET limited_to='a-later-word'";
    assert!(store.conn.execute(change, []).is_err());
    store
        .conn
        .execute_batch(&format!("PRAGMA ignore_check_constraints=1; {change};"))
        .unwrap();
    assert!(store.limited_session("child", "work").is_err());
    assert!(store.delegate_link("child").unwrap().is_none());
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
    store
        .begin_group(&request, &folder(), &plans, admission(true, 12))
        .unwrap();
    let check = |store: &Store| {
        check_session(store, "ordinary", DelegateAccess::Parent, false, false);
        check_session(store, "limited", DelegateAccess::FilesOnly, false, false);
    };
    check(&store);
    store.close().unwrap();
    for now in [30, 40] {
        let store = Store::open(&path, now).unwrap();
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
        ("files-only", "parent", DelegateAccess::FilesOnly),
    ] {
        let store = store_in_temp("limits-standing");
        begin_thread(&store, "parent", "Check");
        for (child, access) in [("one", one), ("two", two)] {
            let mut request = task();
            request.key = child.into();
            let plan = limited(child, DelegateAccess::Commands);
            store
                .begin_group(&request, &folder(), &[plan], admission(true, 12))
                .unwrap();
            store.finish_turn(child, 1, &TurnState::Failed, None, 13).unwrap();
            store.finish_task(child, 1, 13).unwrap();
            store
                .conn
                .execute("UPDATE tasks SET limited_to=?1 WHERE child_thread=?2", [access, child])
                .unwrap();
        }
        let chosen = store.standing_choices("parent", 1).unwrap();
        let found: Vec<_> = chosen
            .iter()
            .map(|choice| choice.effective(&chosen).target.access)
            .collect();
        assert!(chosen.iter().any(|choice| choice.target.access.exceeds(lower)));
        assert_eq!(found, [lower; 2], "{one} {two}");
    }
}

#[test]
fn databases_without_assignment_sources_keep_their_work_separate() {
    for version in [79, 81] {
        let dir = tempfile::tempdir().unwrap();
        let earlier = dir.path().join(schema::file_name(version, schema::SCHEMA));
        let store = Store::open(&earlier, 1).unwrap();
        begin_thread(&store, "parent", "Check");
        launch(&store, &task(), "reader");
        store.close().unwrap();
        let saved = std::fs::read(&earlier).unwrap();

        let current = Store::open(&database_in(dir.path()), 14).unwrap();
        assert!(current.list_threads().unwrap().is_empty());
        current.close().unwrap();
        assert!(std::fs::read(earlier).unwrap() == saved);
    }
}

#[test]
fn a_selection_changed_before_the_transaction_cannot_overwrite_a_retry_or_replacement() {
    for retry in [false, true] {
        let store = store_in_temp("choice-admission");
        begin_thread(&store, "parent", "Check");
        let prior = launch(&store, &task(), "reader");
        store.finish_turn("reader", 1, &TurnState::Failed, None, 13).unwrap();
        store.finish_task("reader", 1, 13).unwrap();
        let mut request = task();
        request.key = "again".into();
        let evidence = store.assignment_evidence("parent", 1, 1).unwrap();
        assert_eq!(evidence.saved[0].task, prior);
        request.evidence = Some(Box::new(evidence));
        request.assignments[0].replaces_task = Some(prior.clone());
        if retry {
            request.retries.insert(0, prior.clone());
        } else {
            request.assignments[0].model = "replacement".into();
            request.reviewed_target = Some(true);
            request.replaces.push(prior.clone());
            request.replacements.insert(
                prior.clone(),
                Replacement {
                    index: 0,
                    in_place: false,
                },
            );
        }
        assert_eq!(
            store
                .conn
                .execute("UPDATE tasks SET limited_to='files-only' WHERE id=?1", [&prior])
                .unwrap(),
            1
        );
        let plan = limited("next", DelegateAccess::Commands);
        assert!(
            store
                .begin_group(&request, &folder(), &[plan], admission(false, 14))
                .is_err()
        );
        let choices = store.standing_choices("parent", 1).unwrap();
        assert_eq!(choices.len(), 1);
        assert!(choices[0].retry_available());
        assert!(store.prior_group(&request).unwrap().is_none());
        store
            .conn
            .execute("UPDATE tasks SET limited_to='commands' WHERE id=?1", [&prior])
            .unwrap();
        store
            .begin_group(
                &request,
                &folder(),
                &[limited("next", DelegateAccess::Commands)],
                admission(false, 15),
            )
            .unwrap();
    }
}

fn failed_members(store: &Store) -> [String; 2] {
    begin_thread(store, "parent", "Check");
    let mut first = task();
    first.assignments.extend(task().assignments);
    let plans = ["one", "two"].map(|child| limited(child, DelegateAccess::Commands));
    let (_, tasks) = store
        .begin_group(&first, &folder(), &plans, admission(true, 12))
        .unwrap();
    for child in ["one", "two"] {
        store.finish_turn(child, 1, &TurnState::Failed, None, 13).unwrap();
        store.finish_task(child, 1, 13).unwrap();
    }
    [tasks[0].id.clone(), tasks[1].id.clone()]
}

fn retry_members(store: &Store, ids: &[String]) -> DelegateGroup {
    let mut request = task();
    request.key = "again".into();
    request.assignments = ids
        .iter()
        .map(|id| {
            let mut assignment = task().assignments.pop().unwrap();
            assignment.replaces_task = Some(id.clone());
            assignment
        })
        .collect();
    request.retries = ids.iter().cloned().enumerate().collect();
    request.evidence = Some(Box::new(store.assignment_evidence("parent", 1, 1).unwrap()));
    request
}

#[test]
fn transport_replay_keeps_each_members_source_and_one_retry_across_restart() {
    for reversed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = database_in(dir.path());
        let store = Store::open(&path, 1).unwrap();
        let mut sources = failed_members(&store);
        if reversed {
            sources.reverse();
        }
        let mut request = retry_members(&store, &sources);
        let plans = ["first", "second"].map(|child| limited(child, DelegateAccess::Commands));
        let (receipt, _) = store
            .begin_group(&request, &folder(), &plans, admission(false, 14))
            .unwrap();
        store.close().unwrap();
        let store = Store::open(&path, 15).unwrap();
        assert_eq!(store.prior_group(&request).unwrap().unwrap(), (receipt.clone(), true));
        request.assignments.swap(0, 1);
        assert!(!store.prior_group(&request).unwrap().unwrap().1);
        request.assignments.swap(0, 1);
        for (source, member) in sources.iter().zip(&receipt.tasks) {
            let link: String = store
                .conn
                .query_row(
                    "SELECT value FROM meta JOIN tasks ON tasks.id=value
                 WHERE key='task_retry:'||?1 AND tasks.replaces_task=?1",
                    [source],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(link, member.task);
        }
        request.key = "another".into();
        request.evidence = Some(Box::new(store.assignment_evidence("parent", 1, 1).unwrap()));
        let plans = ["third", "fourth"].map(|child| limited(child, DelegateAccess::Commands));
        assert!(
            store
                .begin_group(&request, &folder(), &plans, admission(false, 16))
                .is_err()
        );
        assert!(store.prior_group(&request).unwrap().is_none());
        let retries: i64 = store
            .conn
            .query_row("SELECT count(*) FROM meta WHERE key GLOB 'task_retry:*'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(retries, 2);
        request.key = "again".into();
        store
            .conn
            .execute(
                "UPDATE tasks SET replaces_task=NULL WHERE id=?1",
                [&receipt.tasks[0].task],
            )
            .unwrap();
        assert!(store.prior_group(&request).is_err());
    }
}

#[test]
fn approving_a_replacement_preserves_a_refused_siblings_source_without_spending_its_retry() {
    let store = store_in_temp("replace-and-refuse");
    let sources = failed_members(&store);
    let mut request = retry_members(&store, &sources);
    request.retries.clear();
    request.assignments[0].access = Some(DelegateAccess::FilesOnly);
    request.replaces.push(sources[0].clone());
    request.replacements.insert(
        sources[0].clone(),
        Replacement {
            index: 0,
            in_place: true,
        },
    );
    request.unapproved.insert(1, None);
    let plans = [
        limited("replacement", DelegateAccess::FilesOnly),
        DelegatePlan::Refused {
            access: DelegateAccess::Commands,
            system_copy: false,
            chosen_mode: None,
            reason: "Unavailable".into(),
        },
    ];
    assert!(
        store
            .begin_group(&request, &folder(), &plans, admission(false, 14))
            .is_err()
    );
    request.reviewed_target = Some(true);
    let (receipt, _) = store
        .begin_group(&request, &folder(), &plans, admission(false, 15))
        .unwrap();
    assert_eq!(store.prior_group(&request).unwrap().unwrap(), (receipt.clone(), true));
    let choices = store.standing_choices("parent", 1).unwrap();
    assert_eq!(choices.len(), 2);
    assert!(choices[0].replaced_in_place());
    assert!(choices[1].retry_available());
    let successor: String = store
        .conn
        .query_row(
            "SELECT value FROM meta WHERE key='task_replaced_by:'||?1",
            [&sources[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(successor, receipt.tasks[0].task);
    discard(store);
}

#[test]
fn the_store_rejects_substitution_and_downgrades_without_committing_a_sibling() {
    let store = store_in_temp("member-check");
    let sources = failed_members(&store);
    let mut request = retry_members(&store, &sources);
    let plans = ["first", "second"].map(|child| limited(child, DelegateAccess::Commands));
    let rejected = |request: &DelegateGroup| {
        assert!(
            store
                .begin_group(request, &folder(), &plans, admission(false, 14))
                .is_err()
        );
        assert!(store.prior_group(request).unwrap().is_none());
        let chosen = store.standing_choices("parent", 1).unwrap();
        assert_eq!(chosen.len(), 2);
        assert!(chosen.iter().all(StandingChoice::retry_available));
    };
    request.assignments.swap(0, 1);
    rejected(&request);
    request.assignments.swap(0, 1);
    request.assignments[1].replaces_task = None;
    rejected(&request);
    request.assignments[1].replaces_task = Some(sources[0].clone());
    rejected(&request);
    request.assignments[1].replaces_task = Some(sources[1].clone());
    store.set_thread_mode("parent", "full-access", 15).unwrap();
    request.evidence = Some(Box::new(store.assignment_evidence("parent", 1, 1).unwrap()));
    store.set_thread_mode("parent", "read-only+never", 16).unwrap();
    rejected(&request);
    discard(store);
}

#[test]
fn a_refused_member_keeps_the_access_it_asked_for() {
    let store = store_in_temp("limits-refused");
    begin_thread(&store, "parent", "Check");
    let mut request = task();
    let mut plans = vec![limited("child", DelegateAccess::Commands)];
    for access in [DelegateAccess::Parent, DelegateAccess::FilesOnly] {
        request.assignments.extend(task().assignments);
        plans.push(DelegatePlan::Refused {
            access,
            system_copy: false,
            chosen_mode: None,
            reason: "Not here.".into(),
        });
    }
    let (receipt, tasks) = store
        .begin_group(&request, &folder(), &plans, admission(true, 12))
        .unwrap();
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
    assert!(store.delegate_link("child").unwrap().is_none());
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
    store
        .begin_group(&group(), &folder(), &plans, admission(true, 12))
        .unwrap();
    let same = |group: &DelegateGroup| store.prior_group(group).unwrap().unwrap().1;
    assert!(same(&group()));
    fn some() -> Option<String> {
        Some("changed".into())
    }
    type Change = fn(&mut DelegateGroup);
    let changes: [(&str, Change); 18] = [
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
        ("source", |group| group.assignments[1].replaces_task = some()),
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

#[test]
fn a_row_without_a_value_that_decides_access_is_never_saved() {
    let store = store_in_temp("required-values");
    begin_thread(&store, "parent", "Check");
    let task = launch(&store, &task(), "child");
    store.finish_turn("child", 1, &TurnState::Done, None, 20).unwrap();
    store.finish_task("child", 1, 20).unwrap();
    assert!(!store.promote("child", &task).unwrap().is_empty());
    for (table, column) in [
        ("threads", "harness_instance"),
        ("threads", "harness_name"),
        ("threads", "mode"),
        ("task_groups", "folder_id"),
        ("tasks", "access"),
        ("tasks", "limited_to"),
        ("tasks", "person_chose"),
        ("promotions", "folder_id"),
        ("promotions", "limited_to"),
    ] {
        let (rows, all): (i64, i64) = store
            .conn
            .query_row(&format!("SELECT count({column}),count(*) FROM {table}"), [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert!(rows > 0 && rows == all, "{table}.{column}");
        let refused = store.conn.execute(&format!("UPDATE {table} SET {column}=NULL"), []);
        assert!(
            refused.unwrap_err().to_string().contains("NOT NULL"),
            "{table}.{column}"
        );
    }
}

fn refusal_with_two_sources() -> (Store, Vec<TaskSummary>) {
    let store = store_in_temp("limits-source");
    begin_thread(&store, "parent", "Check");
    let mut request = task();
    request.assignments.extend(task().assignments);
    request.assignments.extend(task().assignments);
    let plans = [
        ordinary("writer", "full-access"),
        limited("reader", DelegateAccess::FilesOnly),
        DelegatePlan::Refused {
            access: DelegateAccess::Parent,
            system_copy: false,
            chosen_mode: None,
            reason: "Not here.".into(),
        },
    ];
    let (_, tasks) = store
        .begin_group(&request, &folder(), &plans, admission(true, 12))
        .unwrap();
    (store, tasks)
}

#[test]
fn a_named_refusal_can_only_follow_a_stricter_grant_from_the_same_target() {
    let (store, tasks) = refusal_with_two_sources();
    let link = serde_json::json!({
        "claim":"limit","kept":tasks[1].id,"access":"files-only","refused":true,"ends_with_requested":true
    });
    store
        .conn
        .execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES ('message_member:'||?1,?2)",
            (&tasks[2].id, link.to_string()),
        )
        .unwrap();
    assert!(store.assignment_evidence("parent", 1, 1).is_err());
    store
        .conn
        .execute(
            "UPDATE tasks SET replaces_task=?1 WHERE id=?2",
            (&tasks[0].id, &tasks[2].id),
        )
        .unwrap();
    for (access, model, valid) in [
        ("commands", "example", true),
        ("commands", "other", false),
        ("files-only", "example", false),
        ("parent", "example", false),
    ] {
        store
            .conn
            .execute(
                "UPDATE tasks SET limited_to=?1,model=?2 WHERE id=?3",
                (access, model, &tasks[0].id),
            )
            .unwrap();
        let result = store.assignment_evidence("parent", 1, 1);
        if valid {
            let limits = result.unwrap().limits;
            assert_eq!(limits.ordinary[0].1.replacement_source(), Some(&tasks[0].id));
        } else {
            assert!(result.is_err(), "{access} {model}");
        }
    }
    discard(store);
}

#[test]
fn a_refused_limit_requires_the_original_grant_of_its_source() {
    let (store, tasks) = refusal_with_two_sources();
    for (grant, source, access, valid) in [
        ("files-only", 1usize, "files-only", true),
        ("files-only", 0, "files-only", false),
        ("files-only", 1, "commands", false),
        ("commands", 1, "files-only", false),
        ("commands", 1, "commands", true),
    ] {
        assert_eq!(
            store
                .conn
                .execute("UPDATE tasks SET limited_to=?1 WHERE id=?2", (grant, &tasks[1].id))
                .unwrap(),
            1
        );
        let link = serde_json::json!({"claim":"limit","kept":tasks[source].id,"access":access,"refused":true});
        store
            .conn
            .execute(
                "INSERT OR REPLACE INTO meta(key,value) VALUES ('message_member:'||?1,?2)",
                (&tasks[2].id, link.to_string()),
            )
            .unwrap();
        let result = store.assignment_evidence("parent", 1, 1);
        if valid {
            assert_eq!(result.unwrap().limits.ordinary.len(), 1);
        } else {
            assert!(result.is_err(), "{link}");
        }
    }
}

fn moving_retries() -> (AssignmentEvidence, DelegateGroup) {
    let store = store_in_temp("narrow-moves");
    let ids = failed_members(&store);
    let mut evidence = store.assignment_evidence("parent", 1, 1).unwrap();
    let mut request = retry_members(&store, &ids);
    for (index, access) in [DelegateAccess::Commands, DelegateAccess::FilesOnly]
        .into_iter()
        .enumerate()
    {
        let source = &mut evidence.saved[index];
        source.target.access = DelegateAccess::CommandsWithScratch;
        let mut retry = source.clone();
        retry.target.access = access;
        retry.task = format!("retry-{index}");
        source.retry = Some(retry.task.clone());
        request.assignments[index].replaces_task = Some(retry.task.clone());
        request
            .replacements
            .insert(source.task.clone(), Replacement { index, in_place: false });
        evidence.saved.push(retry);
    }
    discard(store);
    (evidence, request)
}

#[test]
fn moving_two_retries_keeps_the_narrower_grant_in_either_order() {
    let (mut evidence, request) = moving_retries();
    for _ in 0..2 {
        let mut limit = RefusedLimit::narrowest(evidence.saved[..2].iter(), None, |_| (false, false)).unwrap();
        evidence.keep_narrowest_move(&mut limit, &request.replacements, &request.assignments);
        assert_eq!(limit.target.access, DelegateAccess::FilesOnly);
        assert_eq!(limit.kept.as_deref(), Some("retry-1"));
        evidence.saved.swap(0, 1);
    }
}

#[test]
fn moving_two_retries_separately_keeps_the_narrower_grant_after_reports_in_either_order() {
    for order in [[0, 1], [1, 0]] {
        let (mut evidence, mut request) = moving_retries();
        let tasks = [0, 1].map(|index| evidence.saved[index].task.clone());
        let mut limit = RefusedLimit::narrowest(evidence.saved[..2].iter(), None, |_| (false, false)).unwrap();
        for index in order {
            let task = &tasks[index];
            let changes = BTreeMap::from([(task.clone(), request.replacements.remove(task).unwrap())]);
            evidence.keep_narrowest_move(&mut limit, &changes, &request.assignments);
            let retry = request.assignments[index].replaces_task.as_ref().unwrap();
            evidence
                .saved
                .retain(|choice| !changes.contains_key(&choice.task) && &choice.task != retry);
        }
        assert_eq!(limit.target.access, DelegateAccess::FilesOnly);
        assert_eq!(limit.kept.as_deref(), Some("retry-1"));
    }
}

#[test]
fn a_standalone_retry_can_narrow_a_team_readers_limit_only_in_the_same_role() {
    for role in ["reviewer", "researcher"] {
        let (mut evidence, mut request) = moving_retries();
        request.replacements.retain(|_, next| next.index == 1);
        for (index, choice) in evidence.saved.iter_mut().enumerate() {
            let team = index % 2 == 0;
            let target = &mut choice.target;
            target.saved = serde_json::from_value(serde_json::json!({
                "team": team.then_some("second-look"),
                "members": [{
                    "role": if team { "reviewer" } else { role },
                    "access": target.access,
                    "target": {"instance": target.instance, "model": target.model, "effort": target.effort}
                }]
            }))
            .unwrap();
        }
        let mut limit = RefusedLimit::narrowest(evidence.saved[..1].iter(), None, |_| (false, false)).unwrap();
        let original = limit.clone();
        evidence.keep_narrowest_move(&mut limit, &request.replacements, &request.assignments);
        if role == "reviewer" {
            assert_eq!(limit.target.access, DelegateAccess::FilesOnly);
            assert_eq!(limit.kept.as_deref(), Some("retry-1"));
        } else {
            assert!(limit == original);
        }
    }
}

#[test]
fn a_second_narrowing_on_the_same_card_accounts_for_both_moved_retries() {
    let (mut evidence, mut request) = moving_retries();
    let mut named = evidence.saved[0].clone();
    named.task = "named".into();
    named.retry = None;
    let mut limit = RefusedLimit::narrowest(std::iter::once(&named), Some(&named.task), |_| ()).unwrap();
    let first = evidence.saved[0].task.clone();
    let earlier = BTreeMap::from([(first.clone(), request.replacements.remove(&first).unwrap())]);
    evidence.keep_narrowest_move(&mut limit, &earlier, &request.assignments);
    assert_eq!(limit.kept.as_deref(), Some("retry-0"));
    evidence.limits.ordinary.push(("refusal".into(), limit));
    request.assignments[0].replaces_task = Some(named.task.clone());
    evidence.saved.push(named);
    let (access, kept) = evidence.linked_limits(&request, 0).unwrap();
    assert_eq!(access, DelegateAccess::FilesOnly);
    assert!(kept.contains("retry-1"));
    assert!(kept.contains("retry-0"));
    request.assignments[0].model = "other".into();
    assert!(evidence.linked_limits(&request, 0).is_none());
}

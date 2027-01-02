use super::limits::task;
use super::*;
use crate::store::{CheckedFolder, DelegatePlan, TaskReturn};
use crowbar_protocol::lever::{DelegateAccess, TaskReport};

fn give(store: &Store, child: &str) -> String {
    let mut request = task();
    request.key = child.into();
    let plan = DelegatePlan::Limited {
        tools: crate::store::DelegateTools::None,
        why: None,
        session_id: None,
        access: DelegateAccess::FilesOnly,
        child: child.into(),
        name: "Example".into(),
        continuation_key: None,
    };
    let folder = CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    };
    let (_, tasks) = store
        .begin_group(&request, &folder, &[plan], admission(true, 12))
        .unwrap();
    tasks[0].id.clone()
}

fn finish(store: &Store, child: &str) {
    store.finish_turn(child, 1, &TurnState::Done, None, 13).unwrap();
    let ended = store.finish_task(child, 1, 13).unwrap().finished().unwrap();
    if child == "reported" {
        let mut ready = ended.ready.unwrap();
        ready.tasks.push(ended.assignment.1.id);
        store.begin_result_turn(&ready, "Results", 14, &[]).unwrap();
        store.finish_turn("parent", 2, &TurnState::Done, None, 15).unwrap();
    }
}

#[test]
fn groups_that_report_together_stay_together_and_none_is_announced_twice() {
    let store = store_in_temp("returns-together");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    store.finish_turn("parent", 1, &TurnState::Done, None, 5).unwrap();
    let reported = give(&store, "reported");
    let waiting = give(&store, "waiting");
    finish(&store, "reported");
    finish(&store, "waiting");
    store.close().unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "UPDATE task_groups SET report='group';
             UPDATE tasks SET notice_turn=1;",
    )
    .unwrap();
    drop(db);
    for now in [20, 21] {
        let store = Store::open(&path, now).unwrap();
        assert!(store.untold_tasks("parent", 2).unwrap().is_empty());
        let tasks = store.task_history("parent", None).unwrap().tasks;
        assert_eq!(tasks.len(), 2);
        assert!(tasks.iter().all(|task| task.report == TaskReport::Group));
        let turn = |id: &str| {
            let task = tasks.iter().find(|task| task.id == id).unwrap();
            let child = &task.child.as_ref().unwrap().thread;
            store.delegate_evidence(child, task, None).unwrap().unwrap().return_turn
        };
        assert_eq!((turn(&reported), turn(&waiting)), (Some(2), None));
        store.close().unwrap();
    }
    let store = Store::open(&path, 22).unwrap();
    let later = give(&store, "later");
    finish(&store, "later");
    assert_eq!(store.untold_tasks("parent", 2).unwrap().len(), 1);
    store.heard_of("parent", 2, &[&later]).unwrap();
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn give_both(store: &Store, report: &TaskReport) -> [String; 2] {
    let mut request = task();
    request.report = report.clone();
    request.assignments.extend(task().assignments);
    let plans = ["chosen", "other"].map(|child| DelegatePlan::Limited {
        tools: crate::store::DelegateTools::None,
        why: None,
        session_id: None,
        access: DelegateAccess::FilesOnly,
        child: child.into(),
        name: "Example".into(),
        continuation_key: None,
    });
    let folder = CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    };
    let (_, tasks) = store
        .begin_group(&request, &folder, &plans, admission(true, 12))
        .unwrap();
    [tasks[0].id.clone(), tasks[1].id.clone()]
}

fn end(store: &Store, child: &str, state: &TurnState) -> Option<TaskReturn> {
    store.finish_turn(child, 1, state, None, 13).unwrap();
    let ended = store.finish_task(child, 1, 13).unwrap().finished().unwrap();
    ended.ready.map(|mut ready| {
        ready.tasks.push(ended.assignment.1.id);
        ready
    })
}

fn report(store: &Store, ready: &TaskReturn) -> u64 {
    let (turn, _) = store.begin_result_turn(ready, "Results", 14, &[]).unwrap();
    store.finish_turn("parent", turn, &TurnState::Done, None, 15).unwrap();
    turn
}

fn begins(store: &Store, origin: Option<TurnOrigin>) -> u64 {
    let turn = match origin {
        None => store.begin_turn("parent", None, "Go on", None, 16),
        origin => store.create_turn("parent", "Go on", origin, 16),
    };
    ended(store, turn.unwrap())
}

fn begins_unsigned(store: &Store) -> u64 {
    ended(store, store.create_turn("parent", "Answer", None, 16).unwrap())
}

fn begins_verified_report(store: &Store) -> u64 {
    let turn = begins(store, Some(TurnOrigin::Harness));
    store.bind_turn_reference("parent", turn, "background-report").unwrap();
    turn
}

fn ended(store: &Store, turn: u64) -> u64 {
    store.finish_turn("parent", turn, &TurnState::Done, None, 17).unwrap();
    turn
}

fn stands(store: &Store, turn: u64) -> bool {
    !store.standing_choices("parent", turn).unwrap().is_empty()
}

fn begin_parent(store: &Store) {
    store.conn.execute("DELETE FROM task_groups", []).unwrap();
    store.conn.execute("DELETE FROM threads", []).unwrap();
    begin_thread(store, "parent", "Check");
    store.finish_turn("parent", 1, &TurnState::Done, None, 5).unwrap();
}

fn in_parent(name: &str, check: impl FnOnce(&Store)) {
    let store = store_in_temp(name);
    let path = store.path().to_owned();
    begin_parent(&store);
    check(&store);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn only_results_descended_from_a_report_keep_its_chosen_limit_until_the_person_writes() {
    for source in ["person", "scheduled", "report"] {
        for chosen in [false, true] {
            for newer in [false, true] {
                in_parent("report-limits", |store| {
                    let assign = |turn, child: &str, chosen| {
                        let mut request = task();
                        request.turn = turn;
                        request.key = child.into();
                        let plan = super::limits::limited(child, DelegateAccess::FilesOnly);
                        let folder = CheckedFolder {
                            cwd: "/tmp".into(),
                            identity: "folder".into(),
                        };
                        store
                            .begin_group(&request, &folder, &[plan], admission(chosen, 12))
                            .unwrap();
                        end(store, child, &TurnState::Done).unwrap()
                    };
                    let first = match source {
                        "person" => begins(store, None),
                        "scheduled" => begins(store, Some(TurnOrigin::Harness)),
                        _ => begins_verified_report(store),
                    };
                    let ready = assign(first, "first", chosen);
                    if newer {
                        begins(store, None);
                    }
                    let returned = report(store, &ready);
                    let again = report(store, &assign(returned, "next", false));
                    let other = report(store, &assign(1, "unrelated", true));
                    let limited = source == "report" && chosen && !newer;
                    for turn in [first, returned, again, other, begins(store, None)] {
                        let limits = store.report_limits("parent", turn).unwrap();
                        let applies = limited && (turn == returned || turn == again);
                        assert_eq!(limits.len(), usize::from(applies), "{source:?} {chosen} {newer} {turn}");
                        if applies {
                            assert_eq!(limits[0].access, DelegateAccess::FilesOnly);
                            assert!(limits[0].matches_assignment("work", "example", "high"));
                        }
                        assert!(!stands(store, turn));
                    }
                });
            }
        }
    }
}

#[test]
fn a_system_experiment_on_a_report_keeps_only_the_limit_the_person_chose() {
    for chosen in [false, true] {
        in_parent("system-report-limits", |store| {
            if chosen {
                let target = r#"{"instance":"work","model":"example","effort":"high","access":"files-only"}"#;
                store.set_turn_delegate("parent", 1, target).unwrap();
            }
            let mut request = task();
            request.turn = begins_verified_report(store);
            request.assignments[0].access = Some(DelegateAccess::Parent);
            request.assignments[0].workspace = Some(crowbar_protocol::lever::LaunchWorkspace::SystemCopy {});
            let mut plan = super::limits::limited("experiment", DelegateAccess::Commands);
            let DelegatePlan::Limited { tools, .. } = &mut plan else {
                unreachable!()
            };
            *tools = crate::store::DelegateTools::SystemCopy;
            let folder = CheckedFolder {
                cwd: "/tmp".into(),
                identity: "folder".into(),
            };
            let (_, tasks) = store
                .begin_group(&request, &folder, &[plan], admission(true, 12))
                .unwrap();
            assert_eq!(tasks[0].access, DelegateAccess::Commands);
            assert!(tasks[0].system_copy.is_some());
            let returned = report(store, &end(store, "experiment", &TurnState::Done).unwrap());
            let limits = store.report_limits("parent", returned).unwrap();
            assert_eq!(limits.len(), usize::from(chosen), "{limits:?}");
            if chosen {
                assert_eq!(limits[0].access, DelegateAccess::FilesOnly);
            }
        });
    }
}

#[test]
fn the_chosen_limit_covers_each_return_from_the_report_even_after_an_early_read_or_one_wider_grant() {
    for delivery in ["each", "read", "separate"] {
        for once in [false, true] {
            in_parent("report-siblings", |store| {
                let target = r#"{"instance":"work","model":"example","effort":"high","access":"files-only"}"#;
                store.set_turn_delegate("parent", 1, target).unwrap();
                let source = begins_verified_report(store);
                let mut first = task();
                first.turn = source;
                first.report = if delivery == "read" {
                    TaskReport::Group
                } else {
                    TaskReport::Each
                };
                let mut second = task();
                second.turn = source;
                second.key = "other".into();
                second.assignments[0].effort = "low".into();
                let plans = [
                    if once {
                        super::limits::ordinary("chosen", "full-access")
                    } else {
                        super::limits::limited("chosen", DelegateAccess::FilesOnly)
                    },
                    super::limits::ordinary("other", "full-access"),
                ];
                let folder = CheckedFolder {
                    cwd: "/tmp".into(),
                    identity: "folder".into(),
                };
                let separate = delivery == "separate";
                if !separate {
                    first.assignments.extend_from_slice(&second.assignments);
                }
                let (_, tasks) = store
                    .begin_group(&first, &folder, &plans[..first.assignments.len()], admission(true, 12))
                    .unwrap();
                if separate {
                    store
                        .begin_group(&second, &folder, &plans[1..], admission(true, 12))
                        .unwrap();
                }
                let ready = end(store, "chosen", &TurnState::Done);
                if delivery == "read" {
                    store
                        .result_read("parent", &tasks[0].id, source, true, 30)
                        .unwrap()
                        .unwrap();
                } else {
                    report(store, &ready.unwrap());
                }
                let result = report(store, &end(store, "other", &TurnState::Done).unwrap());
                let limits = store.report_limits("parent", result).unwrap();
                assert!(
                    limits
                        .iter()
                        .any(|choice| choice.matches_assignment("work", "example", "high")
                            && choice.access == DelegateAccess::FilesOnly),
                    "{delivery} {once} {limits:?}"
                );
                assert!(!limits.iter().any(|choice| choice.effort == "low"));
            });
        }
    }
}

#[test]
fn a_report_keeps_each_members_chosen_limit_after_a_one_time_wider_grant() {
    for shared in [false, true] {
        for limited in [0, 1] {
            in_parent("report-team", |store| {
                let mut pick =
                    serde_json::json!({"instance":"work","model":"example","effort":"high","access":"parent"});
                let mut members = ["researcher", "reviewer"].map(|role| {
                    serde_json::json!({
                        "role":role,"target":{"instance":"work","model":"example","effort":"high"},"access":"parent"
                    })
                });
                if !shared {
                    members[1]["target"]["instance"] = serde_json::json!("other");
                }
                members[limited]["access"] = serde_json::json!("files-only");
                pick["access"] = members[0]["access"].clone();
                pick["saved"] = serde_json::json!({"team":"second-look","members":members});
                store.set_turn_delegate("parent", 1, &pick.to_string()).unwrap();
                let mut request = task();
                request.turn = begins_verified_report(store);
                let plan = super::limits::ordinary("child", "full-access");
                let folder = CheckedFolder {
                    cwd: "/tmp".into(),
                    identity: "folder".into(),
                };
                store
                    .begin_group(&request, &folder, &[plan], admission(true, 12))
                    .unwrap();
                let turn = report(store, &end(store, "child", &TurnState::Done).unwrap());
                let limits = store.report_limits("parent", turn).unwrap();
                for (index, member) in members.iter().enumerate() {
                    let mut assignment = request.assignments[0].clone();
                    assignment.role = Some(member["role"].as_str().unwrap().into());
                    assignment.instance = member["target"]["instance"].as_str().unwrap().into();
                    assert_eq!(
                        limits
                            .iter()
                            .any(|choice| choice.chosen_access(&assignment) == Some(DelegateAccess::FilesOnly)),
                        index == limited,
                        "{limits:?}"
                    );
                }
            });
        }
    }
}

#[test]
fn each_report_keeps_the_persons_choice_independently_of_what_one_assignment_got() {
    for chosen in DelegateAccess::ALL {
        for actual in DelegateAccess::ALL {
            in_parent("report-selection", |store| {
                let target =
                    serde_json::json!({"instance":"work","model":"example","effort":"high","access":chosen.id()});
                store.set_turn_delegate("parent", 1, &target.to_string()).unwrap();
                let mut request = task();
                request.turn = begins_verified_report(store);
                let plan = if actual.limited() {
                    super::limits::limited("child", actual)
                } else {
                    super::limits::ordinary("child", "full-access")
                };
                let folder = CheckedFolder {
                    cwd: "/tmp".into(),
                    identity: "folder".into(),
                };
                store
                    .begin_group(&request, &folder, &[plan], admission(true, 12))
                    .unwrap();
                let turn = report(store, &end(store, "child", &TurnState::Done).unwrap());
                let limits = store.report_limits("parent", turn).unwrap();
                let selected = limits
                    .iter()
                    .filter(|choice| choice.matches_assignment("work", "example", "high"))
                    .map(|choice| choice.access)
                    .collect::<Vec<_>>();
                assert_eq!(
                    selected,
                    chosen.limited().then_some(chosen).as_slice(),
                    "{chosen:?} {actual:?}"
                );
            });
        }
    }
}

#[test]
fn a_result_read_during_a_different_groups_return_carries_its_report_limit_too() {
    in_parent("report-read", |store| {
        let target = r#"{"instance":"work","model":"example","effort":"high","access":"files-only"}"#;
        store.set_turn_delegate("parent", 1, target).unwrap();
        give(store, "earlier");
        let mut request = task();
        request.turn = begins_verified_report(store);
        let task = super::limits::launch(store, &request, "later");
        let parent_turn = report(store, &end(store, "earlier", &TurnState::Done).unwrap());
        assert!(store.report_limits("parent", parent_turn).unwrap().is_empty());
        end(store, "later", &TurnState::Done).unwrap();
        store
            .result_read("parent", &task, parent_turn, true, 30)
            .unwrap()
            .unwrap();
        let limits = store.report_limits("parent", parent_turn).unwrap();
        assert!(
            limits
                .iter()
                .any(|choice| choice.matches_assignment("work", "example", "high")
                    && choice.access == DelegateAccess::FilesOnly),
            "{limits:?}"
        );
        assert!(store.report_limits("parent", begins(store, None)).unwrap().is_empty());
    });
}

#[test]
fn a_target_the_person_chose_stands_while_its_group_still_reports() {
    for choice in [TaskReport::Each, TaskReport::Group] {
        in_parent("choice-read", |store| {
            let [chosen, _] = give_both(store, &choice);
            end(store, "chosen", &TurnState::Failed);
            store.result_read("parent", &chosen, 1, true, 30).unwrap();
            let next = begins(store, None);
            assert!(stands(store, 1) && stands(store, next));
            let turn = report(store, &end(store, "other", &TurnState::Done).unwrap());
            assert!(stands(store, turn), "{choice:?}");
            assert!(!stands(store, begins(store, None)), "{choice:?}");
        });
        in_parent("choice-read-all", |store| {
            let both = give_both(store, &choice);
            end(store, "chosen", &TurnState::Failed);
            end(store, "other", &TurnState::Done);
            let turn = begins(store, None);
            for task in &both {
                store.result_read("parent", task, turn, true, 30).unwrap();
            }
            assert!(stands(store, turn) && !stands(store, begins(store, None)), "{choice:?}");
        });
    }
    in_parent("choice-reported", |store| {
        give_both(store, &TaskReport::Each);
        let first = report(store, &end(store, "chosen", &TurnState::Failed).unwrap());
        assert!(stands(store, first));
        let last = report(store, &end(store, "other", &TurnState::Done).unwrap());
        assert_eq!(last, first + 1);
        assert!(stands(store, last) && !stands(store, begins(store, None)));
    });
}

#[test]
fn a_target_the_person_chose_stands_until_the_parent_was_told_and_the_person_wrote_since() {
    use TurnState::{Failed, Interrupted};
    let told = [true, true, false];
    let never = [true; 3];
    let closed = [false; 3];
    in_parent("choice-table", |store| {
        for (way, alone, beside) in [
            ("nothing", never, never),
            ("notice", never, never),
            ("message", never, never),
            ("handoff", never, never),
            ("its turn failed and the task has yet to end", never, never),
            ("read", told, never),
            ("read again later", told, never),
            ("read, another result again later", told, told),
            ("report", told, never),
            ("own task stop under way", never, never),
            ("own task stop done", never, never),
            ("own group stop under way", told, told),
            ("own group stop done", told, told),
            ("the person's group stop", closed, closed),
            ("the person's thread stop", closed, closed),
            ("approved", [true, false, false], never),
            ("approved, its result again later", [true, false, false], never),
            ("approved, a notice later", [true, false, false], never),
            (
                "approved, both read, its result again later",
                [true, false, false],
                [true, false, false],
            ),
            ("approved without naming it", never, never),
        ] {
            for (others, expected) in [(false, alone), (true, beside)] {
                for choice in [TaskReport::Each, TaskReport::Group] {
                    for (later, expected) in [
                        ("same turn", expected[0]),
                        ("a turn Lever began", expected[1]),
                        ("the answer to an act as root", expected[1]),
                        ("the person's turn", expected[2]),
                    ] {
                        if way == "report" && others && choice == TaskReport::Group {
                            continue;
                        }
                        begin_parent(store);
                        let [chosen, other] = give_both(store, &choice);
                        if !others {
                            store.conn.execute("DELETE FROM tasks WHERE id=?1", [&other]).unwrap();
                        }
                        let ending = if others { Failed } else { Interrupted };
                        let turn = hears(store, way, [&chosen, &other], others, ending);
                        let at = match later {
                            "same turn" => turn,
                            "a turn Lever began" => begins(store, Some(TurnOrigin::TaskResult)),
                            "the answer to an act as root" => begins_unsigned(store),
                            _ => begins(store, None),
                        };
                        if at > turn {
                            hears_later(store, way, [&chosen, &other], others, at);
                        }
                        let said = format!("{way}, others {others}, {choice:?}, {later}");
                        assert_eq!(stands(store, at), expected, "{said}");
                        if !expected {
                            for origin in [Some(TurnOrigin::Harness), None] {
                                assert!(!stands(store, begins(store, origin)), "{said}");
                            }
                        }
                    }
                }
            }
        }
    });
}

fn hears_later(store: &Store, way: &str, [chosen, other]: [&str; 2], others: bool, turn: u64) {
    if way.contains("its result again") || way == "read again later" {
        store.result_read("parent", chosen, turn, true, 30).unwrap();
    } else if way.contains("a notice later") {
        store.heard_of("parent", turn, &[chosen]).unwrap();
    } else if others && way.contains("another result again") {
        store.result_read("parent", other, turn, true, 30).unwrap();
    }
}

fn hears(store: &Store, way: &str, [chosen, other]: [&str; 2], others: bool, ending: TurnState) -> u64 {
    use crate::store::GroupStop;
    use crowbar_protocol::lever::TaskChild;
    let child = TaskChild {
        thread: "chosen".into(),
        turn: 1,
    };
    let group: String = store
        .conn
        .query_row("SELECT group_id FROM tasks WHERE id=?1", [chosen], |row| row.get(0))
        .unwrap();
    let stop = |by_person| GroupStop {
        parent: "parent".into(),
        group: group.clone(),
        children: vec![child.clone()],
        attached: Vec::new(),
        input_owners: Vec::new(),
        input_turns: Vec::new(),
        by_person,
    };
    let stopped = |done: bool| {
        if done {
            end(store, "chosen", &TurnState::Stopped);
        }
    };
    if way.contains("yet to end") {
        store.finish_turn("chosen", 1, &TurnState::Failed, None, 13).unwrap();
        assert!(stands(store, 1));
        return begins(store, None);
    }
    if !way.contains("stop") {
        let ready = end(store, "chosen", &ending);
        if way == "report" {
            store
                .conn
                .execute("UPDATE task_groups SET delivery='ready' WHERE delivery='held'", [])
                .unwrap();
            let ready = ready.unwrap_or_else(|| TaskReturn {
                tasks: vec![chosen.into()],
                recovered: true,
                parent: "parent".into(),
                turn: 1,
                group: group.clone(),
                instance: "claude-code".into(),
                cwd: "/tmp".into(),
            });
            return report(store, &ready);
        }
    }
    let turn = begins(store, None);
    match way {
        "notice" | "handoff" => store.heard_of("parent", turn, &[chosen]).unwrap(),
        _ if way.starts_with("read") => {
            store.result_read("parent", chosen, turn, true, 30).unwrap();
            if others && way.contains("another result again") {
                end(store, "other", &TurnState::Done);
                store.result_read("parent", other, turn, true, 30).unwrap();
            }
        }
        _ if way.starts_with("approved") => {
            let mut request = task();
            request.turn = turn;
            request.key = "approved".into();
            let named = way != "approved without naming it";
            if named {
                request.assignments[0].replaces_task = Some(chosen.into());
                request.assignments[0].model = "replacement".into();
                request.reviewed_target = Some(true);
                request.evidence = Some(Box::new(store.assignment_evidence("parent", turn, turn).unwrap()));
                request.replaces.push(chosen.into());
                request.replacements.insert(
                    chosen.into(),
                    Replacement {
                        index: 0,
                        in_place: false,
                    },
                );
            }
            let plan = |child: &str| DelegatePlan::Limited {
                tools: crate::store::DelegateTools::None,
                why: None,
                session_id: None,
                access: DelegateAccess::FilesOnly,
                child: child.into(),
                name: "Example".into(),
                continuation_key: None,
            };
            let folder = CheckedFolder {
                cwd: "/tmp".into(),
                identity: "folder".into(),
            };
            let give = |child: &str| store.begin_group(&request, &folder, &[plan(child)], admission(false, 18));
            assert!(give("parent").is_err());
            let settled = "SELECT count(*) FROM tasks WHERE replaced_turn IS NOT NULL";
            let settled = || store.conn.query_row(settled, [], |row| row.get::<_, i64>(0)).unwrap();
            assert_eq!(settled(), 0);
            give("replacement").unwrap();
            assert_eq!(settled(), i64::from(named));
            if way.contains("both read") {
                store.result_read("parent", chosen, turn, true, 30).unwrap();
                if others {
                    end(store, "other", &TurnState::Done);
                    store.result_read("parent", other, turn, true, 30).unwrap();
                }
            }
        }
        "own task stop under way" | "own task stop done" => {
            store.cancel_task(&child).unwrap();
            stopped(way.ends_with("done"));
        }
        "own group stop under way" | "own group stop done" | "the person's group stop" => {
            store.stop_group(&stop(way.starts_with("the person")), 13).unwrap();
            stopped(!way.ends_with("way"));
        }
        "the person's thread stop" => {
            store.stop_tasks(Some("parent"), None, None).unwrap();
            stopped(true);
        }
        _ => {}
    }
    turn
}

#[test]
fn a_choice_that_ended_stays_ended_whichever_result_the_parent_reads_again() {
    for replaced in [false, true] {
        in_parent("choice-ended", |store| {
            let both = give_both(store, &TaskReport::Each);
            let first = report(store, &end(store, "chosen", &TurnState::Failed).unwrap());
            if replaced {
                store
                    .conn
                    .execute(
                        "UPDATE tasks SET replaced_turn=?1 WHERE id=?2",
                        params![first as i64, both[0]],
                    )
                    .unwrap();
            }
            let last = report(store, &end(store, "other", &TurnState::Failed).unwrap());
            assert!(stands(store, last));
            for task in &both {
                let turn = begins(store, None);
                assert!(!stands(store, turn), "replaced: {replaced}");
                store.result_read("parent", task, turn, true, 30).unwrap();
                assert!(!stands(store, turn), "replaced: {replaced}");
            }
        });
    }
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
            assert!(stands(store, begins(store, None)));
            let ready = end(store, "other", &TurnState::Done);
            assert_eq!(ready.is_some(), each);
            if let Some(ready) = ready {
                let turn = report(store, &ready);
                assert!(stands(store, turn) && stands(store, begins(store, None)));
            }
        });
    }
}

#[test]
fn stopping_a_held_group_updates_its_owners_list_row() {
    in_parent("stop-held", |store| {
        give_both(store, &TaskReport::Group);
        end(store, "chosen", &TurnState::Done);
        store.take_list_changes().unwrap();
        end(store, "other", &TurnState::Interrupted);
        let changed = || {
            let ids = store.take_list_changes().unwrap();
            store
                .changed_threads(&ids)
                .unwrap()
                .into_iter()
                .find(|row| row.id == "parent")
                .unwrap()
        };
        assert!(changed().result_on_hold);
        let group: String = store
            .conn
            .query_row("SELECT id FROM task_groups", [], |row| row.get(0))
            .unwrap();
        let stop = store.group_to_stop("parent", &group, true).unwrap().unwrap();
        store.stop_group(&stop, 14).unwrap();
        assert!(!changed().result_on_hold);
    });
}

struct Standing {
    report: &'static str,
    within: bool,
    delivery: &'static str,
    on_hold: bool,
    revision: i64,
    state: &'static str,
    read: Option<i64>,
    told: Option<i64>,
    returned: Option<i64>,
    report_turn: &'static str,
    other: &'static str,
}

impl Standing {
    fn every() -> Vec<Self> {
        let mut every = Vec::new();
        for report in ["each", "group"] {
            for delivery in ["collecting", "ready", "held", "suppressed", "delivered", "manual"] {
                for state in ["working", "done", "interrupted", "refused"] {
                    for other in ["working", "done", "read", "reported"] {
                        for bits in 0..=u8::MAX {
                            let on = |bit: u8| bits & (1 << bit) != 0;
                            let standing = Self {
                                report,
                                within: on(7),
                                delivery,
                                state,
                                other,
                                on_hold: on(0),
                                revision: if on(6) { 2 } else { 0 },
                                read: on(1).then_some(if on(2) { 3 } else { 2 }),
                                told: on(3).then_some(2),
                                returned: on(4).then_some(3),
                                report_turn: if on(5) { "interrupted" } else { "done" },
                            };
                            if standing.possible() && (on(1) || !on(2)) {
                                every.push(standing);
                            }
                        }
                    }
                }
            }
        }
        every
    }

    fn possible(&self) -> bool {
        let heard = self.returned.is_some() || self.read.is_some();
        let all_ended = self.state != "working" && self.other != "working";
        let open = ["collecting", "ready", "held"].contains(&self.delivery);
        (open || !self.on_hold && self.told.is_none())
            && (self.report_turn == "done" || self.read == Some(3) || self.returned.is_some())
            && (self.state != "working" || !heard && self.told.is_none())
            && (self.state != "refused" || self.read.is_none() && self.told.is_none())
            && (self.state != "refused" || self.report == "group" || self.returned.is_none())
            && (self.returned.is_none() || self.read.is_none() || self.state == "interrupted")
            && match self.delivery {
                "collecting" => !all_ended && self.state != "interrupted" && self.each_reports_alone(),
                "ready" => all_ended && (self.report == "group" || !self.on_hold) && self.each_reports_alone(),
                "held" => {
                    self.revision > 0 && (self.on_hold || self.state == "interrupted") && self.each_reports_alone()
                }
                "delivered" => {
                    all_ended && (self.returned.is_some() || self.finished_read() || self.state == "refused")
                }
                "manual" => {
                    all_ended
                        && self.other != "done"
                        && (self.finished_read() || self.state == "refused" || heard)
                        && (self.state != "interrupted" || self.returned.is_some())
                }
                _ => true,
            }
    }

    fn each_reports_alone(&self) -> bool {
        self.report == "each" || self.within || self.returned.is_none() && self.other != "reported"
    }

    fn finished_read(&self) -> bool {
        self.read.is_some() && self.state != "interrupted"
    }

    fn arrived(&self) -> Option<u64> {
        let turn = self.returned.or(self.read.filter(|_| self.finished_read()))?;
        Some(turn as u64)
    }

    fn save(&self, store: &Store, tasks: &[String; 2]) {
        let turn = (self.delivery == "delivered").then_some(3);
        store
            .conn
            .execute(
                "UPDATE task_groups SET report=?1,delivery=?2,on_hold=?3,return_turn=?4,within_task=?5",
                params![
                    self.report,
                    self.delivery,
                    self.on_hold,
                    turn,
                    self.within.then_some(&tasks[1])
                ],
            )
            .unwrap();
        store
            .conn
            .execute("UPDATE task_groups SET recovery_version=?1", [self.revision])
            .unwrap();
        let ended = |state: &str| (state != "working").then_some(13);
        let row = "UPDATE tasks SET state=?2,ended_at=?3,read_turn=?4,notice_turn=?5,return_turn=?6,
                child_thread=CASE WHEN ?2='refused' THEN NULL WHEN position=0 THEN 'chosen' ELSE 'other' END,
                child_turn=CASE WHEN ?2<>'refused' THEN 1 END WHERE id=?1";
        store
            .conn
            .execute(
                row,
                params![
                    tasks[0],
                    self.state,
                    ended(self.state),
                    self.read,
                    self.told,
                    self.returned
                ],
            )
            .unwrap();
        let (state, read, returned) = match self.other {
            "read" => ("done", Some(2), None),
            "reported" => ("done", None, Some(3)),
            state => (state, None, None),
        };
        store
            .conn
            .execute(row, params![tasks[1], state, ended(state), read, read, returned])
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE turns SET state=?1 WHERE thread_id='parent' AND turn_number=3",
                [self.report_turn],
            )
            .unwrap();
    }
}

#[test]
fn every_reader_agrees_on_where_a_result_stands() {
    let every = Standing::every();
    assert!(every.len() > 1000, "{}", every.len());
    in_parent("standing", |store| check_readers(store, &every));
}

fn check_readers(store: &Store, every: &[Standing]) {
    use crowbar_protocol::lever::RecoveryState;
    let tasks = give_both(store, &TaskReport::Each);
    for child in ["chosen", "other"] {
        store.finish_turn(child, 1, &TurnState::Done, None, 13).unwrap();
    }
    for origin in [None, Some(TurnOrigin::TaskResult)] {
        let turn = store.create_turn("parent", "Go on", origin, 14).unwrap();
        store.finish_turn("parent", turn, &TurnState::Done, None, 15).unwrap();
    }
    let group: String = store
        .conn
        .query_row("SELECT id FROM task_groups", [], |row| row.get(0))
        .unwrap();
    let target = TaskReturn {
        tasks: Vec::new(),
        recovered: false,
        parent: "parent".into(),
        turn: 1,
        group: group.clone(),
        instance: "claude-code".into(),
        cwd: "/tmp".into(),
    };
    store.conn.execute_batch("BEGIN").unwrap();
    for standing in every {
        standing.save(store, &tasks);
        let [shown, beside] = store.group_tasks("parent", &group).unwrap().try_into().unwrap();
        let state = shown.recovery.map(|recovery| recovery.state);
        let said = format!(
            "{} within={} {} on_hold={} revision={} {} read={:?} told={:?} returned={:?} {} other={}: {state:?}",
            standing.report,
            standing.within,
            standing.delivery,
            standing.on_hold,
            standing.revision,
            standing.state,
            standing.read,
            standing.told,
            standing.returned,
            standing.report_turn,
            standing.other
        );
        let ended = standing.state != "working";
        let open = ["collecting", "ready", "held"].contains(&standing.delivery);
        let next = store
            .group_results(&target, &[])
            .unwrap()
            .iter()
            .any(|result| result.task.id == tasks[0]);

        assert_eq!(shown.return_pending, next, "{said}");
        assert!(!next || ended && open && standing.arrived().is_none(), "{said}");
        let released = standing.delivery == "ready" && standing.state == "interrupted";
        assert!(!released || next || standing.returned.is_some(), "{said}");

        let interrupted = standing.report_turn == "interrupted" && standing.arrived() == Some(3);
        let told = state == Some(RecoveryState::ReturnInterrupted { turn: 3 });
        assert!(!interrupted || told, "{said}");
        assert!(!told || interrupted || !open && standing.arrived().is_none(), "{said}");
        if standing.report == "group" && standing.delivery == "held" && standing.other == "done" {
            let heard = standing.state != "interrupted" || standing.read.or(standing.returned).is_some();
            let released = standing.within && !standing.on_hold && ended && heard;
            assert_eq!(beside.return_pending, released, "{said}");
        }
        let held = state.is_some_and(RecoveryState::held);
        assert!(!held || !next && standing.arrived().is_none(), "{said}");
        if !standing.within {
            let interrupted = standing.state == "interrupted" && standing.returned.is_none();
            let outstanding = standing.other == "done" || standing.state == "done" && standing.arrived().is_none();
            let can_return = ended && standing.other != "working";
            let expected =
                standing.delivery == "held" && can_return && (interrupted || standing.on_hold && outstanding);
            assert_eq!(summary_of(store, "parent").result_on_hold, expected, "{said}");
            let links = store.task_decision_links("parent").unwrap();
            assert_eq!(links.len(), usize::from(expected), "{said}");
            if let Some(link) = links.first() {
                assert_eq!((&link.thread, link.turn), (&target.parent, target.turn), "{said}");
                assert_eq!(link.target.group(), Some(group.as_str()), "{said}");
                assert!(link.matches_tasks(&[shown, beside]), "{said}");
            }
            if standing.delivery == "held" && standing.on_hold {
                store
                    .conn
                    .execute("UPDATE task_groups SET needs_decision=1", [])
                    .unwrap();
                assert_eq!(summary_of(store, "parent").result_on_hold, expected, "restart: {said}");
                store
                    .conn
                    .execute("UPDATE task_groups SET needs_decision=0", [])
                    .unwrap();
            }
        }

        let untold = store
            .untold_tasks("parent", 2)
            .unwrap()
            .iter()
            .any(|untold| untold.task.id == tasks[0]);
        let new = open && ended && standing.arrived().is_none() && standing.read.or(standing.told).is_none();
        assert_eq!(untold, new && standing.state != "refused", "{said}");

        if ended && standing.arrived().is_none() && standing.other == "working" {
            let progress = store.task_progress("parent", "/tmp").unwrap();
            let task = progress.iter().find(|task| task.result.task.id == tasks[0]).unwrap();
            assert!(!task.report_suppressed || !next, "{said}");
            assert!(task.report_suppressed || next || standing.report == "group", "{said}");
        }

        store.close_heard_group(&group).unwrap();
        let delivery: String = store
            .conn
            .query_row("SELECT delivery FROM task_groups", [], |row| row.get(0))
            .unwrap();
        if delivery != standing.delivery {
            let closed = store.group_tasks("parent", &group).unwrap().remove(0);
            assert!(!closed.return_pending && delivery == "manual", "{said}");
            assert!(standing.arrived().is_some() || standing.state == "refused", "{said}");
        }
    }
    store.conn.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn a_turn_stop_of_a_report_keeps_its_receipt_without_offering_an_interrupted_return() {
    for stop in [true, false] {
        let mut store = store_in_temp("stop-report");
        let path = store.path().to_owned();
        begin_thread(&store, "parent", "Check");
        store.finish_turn("parent", 1, &TurnState::Done, None, 11).unwrap();
        let task = give(&store, "child");
        store.finish_turn("child", 1, &TurnState::Done, None, 13).unwrap();
        let mut ready = store
            .finish_task("child", 1, 13)
            .unwrap()
            .finished()
            .unwrap()
            .ready
            .unwrap();
        ready.tasks.push(task.clone());
        store.begin_result_turn(&ready, "Results", 14, &[]).unwrap();
        if stop {
            store.mark_turn_stopping("parent", 2).unwrap();
        }
        for now in [20, 30] {
            store.close().unwrap();
            store = Store::open(&path, now).unwrap();
            let receipt: (String, i64, bool) = store
                .conn
                .query_row(
                    "SELECT arrival,turn,turn_interrupted FROM task_arrivals WHERE task=?1",
                    [&task],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(receipt, ("arrived".into(), 2, !stop));
            assert!(store.untold_tasks("parent", 2).unwrap().is_empty());
        }
        discard(store);
    }
}

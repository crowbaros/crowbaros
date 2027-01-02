use super::branches::Tree;
use super::limits::ordinary;
use super::*;
use crate::observation::Observation;
use crate::project::actions::CopySetup;
use crate::project::{Folder, FolderFingerprint};
use crate::store::{
    CheckedFolder, ChosenCopy, CopyAdmission, CopyRoot, DelegateGroup, DelegatePlan, DiscussionScope, NewTaskMessage,
    PostResult, TakenAlternative, TakenCopy, TaskEvidence,
};
use crowbar_protocol::lever::{
    CopyFolder, CreateProjectCopy, DelegateAccess, DelegateOutcome, LaunchCopy, LaunchWorkspace, ProjectCopies,
    ProjectCopy, TaskChild, TaskCopy, TaskReport, TaskSummary,
};

struct Copies {
    tree: Tree,
}

fn place(path: &str, identity: &str) -> CheckedFolder {
    CheckedFolder {
        cwd: path.into(),
        identity: identity.into(),
    }
}

fn folder() -> CheckedFolder {
    place("/work", "folder")
}

fn copy_root() -> CopyRoot {
    CopyRoot {
        project: CopyFolder {
            path: "/work".into(),
            identity: "folder".into(),
        },
        managed: None,
    }
}

fn working(copy: &ProjectCopy) -> CheckedFolder {
    place(&copy.working.path, &copy.working.identity)
}

fn folders(copy: &ProjectCopy) -> [Folder; 1] {
    [Folder {
        path: copy.working.path.clone(),
        identity: copy.working.identity.clone(),
    }]
}

fn taken(copy: &ProjectCopy, why: &str, at: i64) -> TakenCopy {
    TakenCopy {
        alternative: None,
        copy: copy.clone(),
        folder: FolderFingerprint::checked(&folders(copy)),
        read: Some(Observation::take(std::path::Path::new("/"), None, at)),
        why: Some(why.into()),
    }
}

fn plan(child: &str, session: Option<&str>, taken: Option<TakenCopy>) -> DelegatePlan {
    let mut plan = ordinary(child, "full-access");
    if let DelegatePlan::Parent { copy, session_id, .. } = &mut plan {
        *copy = taken.map(Box::new);
        *session_id = session.map(Into::into);
    }
    plan
}

impl Copies {
    fn new(name: &str) -> Self {
        let tree = Tree::new(name);
        tree.limits.set(BranchLimits { levels: 4, active: 12 });
        tree.store
            .conn
            .execute_batch(
                "INSERT INTO projects(id,name) VALUES ('p','Notes');
                 INSERT INTO project_folders(project,path,identity,main) VALUES ('p','/work','folder',1);
                 UPDATE threads SET cwd='/work',project_id='p',project_state='chosen';",
            )
            .unwrap();
        Self { tree }
    }

    fn unheld(&self, id: &str) -> (CreateProjectCopy, ProjectCopy) {
        let path = self.tree.store.copies_directory().unwrap().join(id);
        let copy: ProjectCopy = serde_json::from_value(serde_json::json!({
            "id":id,"project":"p","key":id,"start":"current","source":{"path":"/work","identity":"folder"},
            "working":{"path":path,"identity":format!("in-{id}")},
            "created_at":4,"files":0,"bytes":0,"exclusions":[],
        }))
        .unwrap();
        let request = CreateProjectCopy {
            project: "p".into(),
            key: id.into(),
            folder: None,
            start: copy.start.clone(),
            branch: None,
            exclude: Vec::new(),
            compare_with: None,
        };
        (request, copy)
    }

    fn made(&self, id: &str, parent: &str) -> ProjectCopy {
        let (request, copy) = self.unheld(id);
        self.tree.store.save_task_copy(&request, &copy, parent).unwrap();
        copy
    }

    fn begin(
        &self,
        request: &DelegateGroup,
        given_from: &CheckedFolder,
        plans: &[DelegatePlan],
    ) -> Result<Vec<TaskSummary>, String> {
        let admission = Admission {
            limits: self.tree.limits.get(),
            ..admission(false, 12)
        };
        let begun = self.tree.store.begin_group(request, given_from, plans, admission)?;
        Ok(begun.1)
    }

    fn give(&self, parent: &str, given_from: &CheckedFolder, child: &str, copy: Option<TakenCopy>) -> TaskSummary {
        let request = self.tree.request(parent, 1, &TaskReport::Each);
        let plans = [plan(child, None, copy)];
        self.begin(&request, given_from, &plans).unwrap().remove(0)
    }

    fn again(&self, child: &str, copy: Option<TakenCopy>) -> Result<TaskSummary, String> {
        let mut request = self.tree.request("top", 1, &TaskReport::Each);
        request.assignments[0].continue_child = Some(child.into());
        let plans = [plan(child, Some(child), copy)];
        Ok(self.begin(&request, &folder(), &plans)?.remove(0))
    }

    fn saved(&self, task: &TaskSummary) -> Option<String> {
        let query = "SELECT copy FROM tasks WHERE id=?1";
        let row = self.tree.store.conn.query_row(query, [&task.id], |row| row.get(0));
        row.unwrap()
    }

    fn holds(&self, thread: &str, identity: &str, turn: u64) -> bool {
        let evidence = TaskEvidence::Assignment(turn);
        self.tree.store.task_folder_matches(thread, identity, evidence).unwrap()
    }

    fn count(&self, what: &str) -> i64 {
        let query = format!("SELECT count(*) FROM {what}");
        self.tree.store.conn.query_row(&query, [], |row| row.get(0)).unwrap()
    }

    fn at_home(&self, thread: &str, copy: &ProjectCopy, owner: &str) {
        let store = &self.tree.store;
        assert_eq!(store.copy_owner(thread).unwrap().as_deref(), Some(owner), "{thread}");
        assert!(
            store.catalog_folder_matches(thread, &folders(copy)).unwrap(),
            "{thread}"
        );
        let (found, whole) = store.copy_for_thread(thread).unwrap().unwrap();
        assert_eq!((&*found, whole), (copy, true), "{thread}");
    }
}

#[test]
fn no_alternative_begins_if_one_copy_has_a_different_basis_or_shares_a_folder() {
    let copies = Copies::new("compare-bases");
    let mut request = copies.tree.request("top", 3, &TaskReport::Group);
    request.alternatives = true;
    for member in &mut request.assignments {
        member.access = Some(DelegateAccess::Parent);
    }
    let drafts = ["c-a", "c-b", "c-c"].map(|id| copies.made(id, "top"));
    let version = |index: usize, draft: &ProjectCopy, basis: &str| {
        let mut copy = taken(draft, "", 7);
        let details = crowbar_protocol::lever::Alternative {
            project: draft.project.clone(),
            source_identity: draft.source.identity.clone(),
            working_identity: draft.working.identity.clone(),
            basis: basis.into(),
            observed: 7,
            source_revision: None,
            start_revision: None,
            decision: 0,
            chosen: None,
        };
        copy.alternative = Some(Box::new(TakenAlternative {
            details,
            paths: Default::default(),
        }));
        plan(&format!("child-{index}"), None, Some(copy))
    };
    for changed in 0..3 {
        let plans = [0, 1, 2].map(|i| version(i, &drafts[i], if changed == i { "edited" } else { "original" }));
        assert!(copies.begin(&request, &folder(), &plans).is_err());
        let repeated = [0, 1, 2].map(|i| version(i, &drafts[if changed == i { (i + 1) % 3 } else { i }], "original"));
        assert!(!request.matching_alternatives(&repeated));
        assert!(copies.begin(&request, &folder(), &repeated).is_err());
        assert_eq!(copies.count("tasks"), 0);
        assert_eq!(copies.count("task_groups"), 0);
        assert_eq!(copies.count("threads WHERE id LIKE 'child-%'"), 0);
    }
    let plans = [0, 1, 2].map(|i| version(i, &drafts[i], "original"));
    let store = &copies.tree.store;
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER full BEFORE INSERT ON task_version_paths BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert!(copies.begin(&request, &folder(), &plans).is_err());
    assert_eq!(copies.count("task_groups"), 0);
    assert_eq!(copies.count("tasks"), 0);
    store.conn.execute_batch("DROP TRIGGER full").unwrap();
    let tasks = copies.begin(&request, &folder(), &plans).unwrap();
    assert_eq!(tasks.len(), 3);
    assert_eq!(copies.count("task_version_paths"), 1);
    let group = &tasks[0].group;
    assert!(
        store
            .version_paths("top", group, "original")
            .unwrap()
            .bytes()
            .is_empty()
    );
    assert!(store.version_paths("other", group, "original").is_err());
    assert!(store.version_paths("top", group, "different").is_err());
    for (task, draft) in tasks.iter().zip(&drafts) {
        let alternative = task.alternative().unwrap();
        assert_eq!(alternative.basis, "original");
        assert_eq!(alternative.working_identity, draft.working.identity);
        assert!(alternative.chosen.is_none());
    }
}

#[test]
fn only_an_admitted_copy_can_use_a_hidden_source_and_it_still_needs_its_owner_and_folder() {
    let copies = Copies::new("admitted-copy");
    let store = &copies.tree.store;
    let available = |admitted| match store.project_folder_around("top", "/work", admitted) {
        Ok(Some((project, source))) => {
            assert_eq!(project, "p");
            assert!(source.is("/work", "folder"));
            true
        }
        Ok(None) | Err(crate::project::ProjectError::Invalid(_)) => false,
        Err(error) => panic!("{}", error.message()),
    };
    let checked = [Folder {
        path: "/work".into(),
        identity: "folder".into(),
    }];
    let replaced = [Folder {
        path: "/work".into(),
        identity: "other".into(),
    }];
    let root = copy_root();
    let admitted = CopyAdmission {
        owner: Some("p"),
        checked: &checked,
        root: Some(&root),
    };
    let (_, managed) = copies.unheld("copy");
    for visibility in ["visible", "missing", "removed"] {
        for missing in [false, true] {
            store
                .conn
                .execute("UPDATE project_folders SET missing=?1", [missing])
                .unwrap();
            for archive in [None, Some("archive")] {
                store
                    .conn
                    .execute("UPDATE projects SET visibility=?1,archive_id=?2", (visibility, archive))
                    .unwrap();
                let open = archive.is_none();
                assert_eq!(store.delegation_project("top").unwrap().as_deref(), open.then_some("p"));
                let visible = open && !missing && visibility == "visible";
                assert_eq!(available(None), visible);
                assert_eq!(store.copy_source_visible(&managed).unwrap(), visible);
                assert_eq!(available(Some(admitted)), open);
                assert_eq!(available(Some(CopyAdmission { root: None, ..admitted })), open);
                assert!(!available(Some(CopyAdmission {
                    owner: Some("another"),
                    ..admitted
                })));
                assert!(!available(Some(CopyAdmission {
                    checked: &replaced,
                    ..admitted
                })));
                assert!(!available(Some(CopyAdmission {
                    checked: &[],
                    ..admitted
                })));
            }
        }
    }
}

#[test]
fn an_admitted_copy_requires_the_saved_path_and_identity_among_all_enclosing_folders() {
    let copies = Copies::new("admitted-root");
    let store = &copies.tree.store;
    store
        .conn
        .execute_batch(
            "INSERT INTO project_folders(project,path,identity,main) VALUES ('p','/work/part','part',0);
         UPDATE threads SET cwd='/work/part' WHERE id='top';",
        )
        .unwrap();
    let checked = [
        Folder {
            path: "/work/part".into(),
            identity: "part".into(),
        },
        Folder {
            path: "/work".into(),
            identity: "folder".into(),
        },
    ];
    let around = |admitted: Option<CopyAdmission<'_>>| store.project_folder_around("top", "/work/part", admitted);
    assert!(around(None).unwrap().unwrap().1.is("/work/part", "part"));
    let root = copy_root();
    let admitted = CopyAdmission {
        owner: Some("p"),
        checked: &checked,
        root: Some(&root),
    };
    assert_eq!(around(Some(admitted)).unwrap().unwrap().1, root.project);
    assert!(around(Some(CopyAdmission { root: None, ..admitted })).is_err());
    for (path, identity) in [("/work", "part"), ("/work/part", "folder"), ("/gone", "folder")] {
        let wrong = CopyRoot {
            project: CopyFolder {
                path: path.into(),
                identity: identity.into(),
            },
            managed: None,
        };
        assert!(
            around(Some(CopyAdmission {
                root: Some(&wrong),
                ..admitted
            }))
            .is_err()
        );
    }
}

#[test]
fn a_child_is_in_place_exactly_while_it_and_its_parent_are_where_the_work_was_given() {
    const LINE: [&str; 4] = ["top", "a", "b", "c"];
    for own in 0..8_u8 {
        let copies = Copies::new("copies-place");
        let store = &copies.tree.store;
        let mut given_from = folder();
        for (level, pair) in LINE.windows(2).enumerate() {
            let copy = (own & (1 << level) != 0).then(|| copies.made(&format!("copy-{level}"), pair[0]));
            let task = copies.give(
                pair[0],
                &given_from,
                pair[1],
                copy.as_ref().map(|copy| taken(copy, "", 1)),
            );
            assert_eq!(task.copy.is_some(), copy.is_some());
            let saved = copies.tree.text(
                "SELECT t.cwd||' '||g.folder_id FROM tasks t JOIN task_groups g ON g.id=t.group_id WHERE t.id=?1",
                &task.id,
            );
            assert_eq!(saved, format!("{} {}", given_from.cwd, given_from.identity));
            if let Some(copy) = copy {
                given_from = working(&copy);
            }
            assert_eq!(
                copies.tree.text("SELECT cwd FROM threads WHERE id=?1", pair[1]),
                given_from.cwd
            );
        }
        for moved in 0..16_u8 {
            store.conn.execute_batch("SAVEPOINT here").unwrap();
            let away = |level: usize| moved & (1 << level) != 0;
            for (_, thread) in LINE.iter().enumerate().filter(|(level, _)| away(*level)) {
                let change = "UPDATE threads SET cwd='/elsewhere',copy_id=NULL WHERE id=?1";
                store.conn.execute(change, [thread]).unwrap();
            }
            for (level, child) in LINE.iter().enumerate().skip(1) {
                let here = !away(level) && !away(level - 1);
                let case = format!("{child}, own {own:b}, moved {moved:b}");
                assert_eq!(store.in_place(child).unwrap(), here, "{case}");
                let link = store.delegate_link(child).unwrap().unwrap();
                assert_eq!(link.same_folder, here, "{case}");
                let above = store.threads_above(child).unwrap();
                assert!(above.iter().eq(LINE[..level].iter().rev()), "{case}");
            }
            store.conn.execute_batch("ROLLBACK TO here; RELEASE here").unwrap();
        }
        assert!(!store.in_place("top").unwrap());
        copies.tree.close();
    }
}

fn observe_copy_commits(store: &Store) {
    store
        .conn
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TEMP TABLE copy_commits(id TEXT, level INTEGER);
             CREATE TEMP TRIGGER release_copy BEFORE UPDATE OF setup ON main.project_copies
             WHEN json_extract(OLD.setup,'$.task') IS NOT NULL
             BEGIN
                 INSERT INTO copy_commits SELECT OLD.id,synchronous FROM pragma_synchronous;
             END;
             CREATE TEMP TRIGGER forget_copy BEFORE DELETE ON main.project_copies
             BEGIN
                 INSERT INTO copy_commits SELECT OLD.id,synchronous FROM pragma_synchronous;
             END;",
        )
        .unwrap();
}

fn require_durable_copy_commit(store: &Store, copy: &ProjectCopy) {
    let level: i64 = store
        .conn
        .query_row("SELECT level FROM copy_commits WHERE id=?1", [&copy.id], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(level >= 2, "copy commitment used synchronous={level}");
    require_normal_sync(store);
}

fn require_normal_sync(store: &Store) {
    let normal: i64 = store
        .conn
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap();
    assert_eq!(normal, 1);
}

#[test]
fn forgetting_a_copy_is_durable_before_its_cleanup_marker_can_be_removed() {
    let copies = Copies::new("copies-forgotten");
    let store = &copies.tree.store;
    observe_copy_commits(store);
    let copy = copies.made("copy-1", "top");
    store.forget_unpublished_copy(&copy.id, &copy.working.identity).unwrap();
    assert!(store.unstarted_copies().unwrap().is_empty());
    require_durable_copy_commit(store, &copy);
    copies.tree.close();
}

#[test]
fn keeping_a_copy_durably_protects_it_from_unstarted_task_cleanup() {
    let copies = Copies::new("copies-kept");
    let store = &copies.tree.store;
    observe_copy_commits(store);
    let copy = copies.made("copy-1", "top");
    store.keep_unstarted_copy(&copy.id).unwrap();
    assert!(!store.copy_unstarted(&copy).unwrap());
    require_durable_copy_commit(store, &copy);
    copies.tree.close();
}

#[test]
fn a_copy_is_claimed_with_its_task_or_not_at_all() {
    for (refused, on) in [
        ("tasks", "INSERT ON tasks"),
        ("place", "UPDATE OF copy ON tasks"),
        ("launch", "INSERT ON thread_launches"),
        ("", ""),
    ] {
        let copies = Copies::new("copies-claim");
        let copy = copies.made("copy-1", "top");
        let store = &copies.tree.store;
        observe_copy_commits(store);
        if !on.is_empty() {
            let trigger = format!("CREATE TRIGGER no BEFORE {on} BEGIN SELECT RAISE(ABORT,'no'); END;");
            store.conn.execute_batch(&trigger).unwrap();
        }
        let request = copies.tree.request("top", 1, &TaskReport::Each);
        let begun = copies.begin(
            &request,
            &folder(),
            &[plan("a", None, Some(taken(&copy, "Because.", 7)))],
        );
        let claimed = [
            copies.count("tasks WHERE child_thread='a' AND copy->>'$.copy_id'='copy-1'"),
            copies.count("threads WHERE id='a' AND copy_id='copy-1' AND project_id='p' AND project_state='chosen'"),
            copies.count("thread_launches WHERE thread='a' AND folder_identity='in-copy-1'"),
        ];
        let setup = store.copy_setup(&copy).unwrap().unwrap();
        if on.is_empty() {
            let task = begun.unwrap().remove(0).copy.unwrap();
            assert_eq!(
                (task.made.unwrap(), task.why.as_deref()),
                ((&copy).into(), Some("Because."))
            );
            assert_eq!((claimed, setup), ([1; 3], CopySetup::Used));
            require_durable_copy_commit(store, &copy);
            copies.at_home("a", &copy, "a");
            assert!(!store.copy_unstarted(&copy).unwrap());
        } else {
            assert!(begun.is_err(), "{refused}");
            require_normal_sync(store);
            assert_eq!((claimed, setup), ([0; 3], CopySetup::Task("top".into())), "{refused}");
            assert_eq!(copies.count("threads") + copies.count("task_groups"), 1, "{refused}");
            assert!(store.copy_unstarted(&copy).unwrap(), "{refused}");
        }
        copies.tree.close();
    }
}

#[test]
fn a_child_gets_only_a_copy_that_is_held_for_its_parent_in_the_project_of_its_parent() {
    let copies = Copies::new("copies-held");
    let store = &copies.tree.store;
    let copy = copies.made("copy-1", "top");
    let refused = |case: &str| {
        let request = copies.tree.request("top", 1, &TaskReport::Each);
        let begun = copies.begin(&request, &folder(), &[plan("a", None, Some(taken(&copy, "", 1)))]);
        assert!(begun.is_err(), "{case}");
        assert_eq!(copies.count("threads") + copies.count("tasks"), 1, "{case}");
    };
    let hold = |setup: Option<CopySetup>| {
        let setup = setup.map(|setup| serde_json::to_string(&setup).unwrap());
        store
            .conn
            .execute("UPDATE project_copies SET setup=?1", [setup])
            .unwrap();
    };
    for setup in [
        None,
        Some(CopySetup::Used),
        Some(CopySetup::Task("other".into())),
        Some(CopySetup::Review("top".into())),
        Some(CopySetup::Attempt {
            thread: "top".into(),
            run: "run".into(),
            action: "action".into(),
            result: None,
        }),
    ] {
        let case = format!("{setup:?}");
        hold(setup.clone());
        refused(&case);
        assert_eq!(store.copy_setup(&copy).unwrap(), setup);
    }
    hold(Some(CopySetup::Task("top".into())));
    store.conn.execute("UPDATE threads SET project_id=NULL", []).unwrap();
    refused("the parent left the project");
    store
        .conn
        .execute_batch("INSERT INTO projects(id,name) VALUES ('q','Other'); UPDATE threads SET project_id='q';")
        .unwrap();
    refused("the parent is in another project");
    store.conn.execute("UPDATE threads SET project_id='p'", []).unwrap();
    copies.give("top", &folder(), "a", Some(taken(&copy, "", 1)));
    copies.tree.close();
}

#[test]
fn a_child_of_a_thread_in_a_copy_that_no_thread_owns_gets_the_project_of_its_own_copy() {
    let copies = Copies::new("copies-unowned");
    let store = &copies.tree.store;
    let (request, first) = copies.unheld("copy-1");
    store.save_copy(&request, &first).unwrap();
    let copy = copies.made("copy-2", "top");
    let moved = "UPDATE threads SET cwd=?1,project_id=?2,project_state='matched'";
    store
        .conn
        .execute_batch("INSERT INTO projects(id,name) VALUES ('q','Other');")
        .unwrap();
    for (project, taken_by_child) in [(Some("q"), false), (None, true)] {
        store.conn.execute(moved, params![first.working.path, project]).unwrap();
        let request = copies.tree.request("top", 1, &TaskReport::Each);
        let plans = [plan("a", None, Some(taken(&copy, "", 1)))];
        let begun = copies.begin(&request, &working(&first), &plans);
        assert_eq!(begun.is_ok(), taken_by_child, "{project:?} {begun:?}");
        let owned = "threads WHERE id='a' AND copy_id='copy-2' AND project_id='p' AND project_state='chosen'";
        assert_eq!(copies.count(owned), i64::from(taken_by_child), "{project:?}");
    }
    copies.at_home("a", &copy, "a");
    copies.tree.close();
}

#[test]
fn a_copy_is_listed_unless_an_attached_child_that_is_not_archived_works_in_it() {
    let copies = Copies::new("copies-listed");
    let store = &copies.tree.store;
    let copy = copies.made("copy-1", "top");
    copies.give("top", &folder(), "a", Some(taken(&copy, "", 1)));
    let query = ProjectCopies {
        project: "p".into(),
        id: None,
        before: None,
    };
    let listed = || store.project_copies(&query, &[], false).unwrap().copies.len();
    assert_eq!(listed(), 0);
    for (archived, shown) in [(1, 1), (0, 0)] {
        let set = "UPDATE threads SET archived=?1 WHERE id='a'";
        assert_eq!(store.conn.execute(set, [archived]).unwrap(), 1);
        assert_eq!(listed(), shown, "archived: {archived}");
    }
    store.conn.execute("DELETE FROM threads WHERE id='a'", []).unwrap();
    assert_eq!(listed(), 1);
    copies.tree.close();
}

#[test]
fn a_continued_child_stays_in_its_copy_and_its_new_task_says_so() {
    let copies = Copies::new("copies-again");
    let copy = copies.made("copy-1", "top");
    let other = copies.made("copy-2", "top");
    let first = copies.give("top", &folder(), "a", Some(taken(&copy, "Because.", 7)));
    let saved = copies.saved(&first).unwrap();
    let value: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!((&value["why"], &value["read"]["at"]), (&"Because.".into(), &7.into()));
    copies.tree.keep_sessions();
    for turn in 2..4 {
        copies.tree.end("a", &TurnState::Done);
        for wrong in [None, Some(taken(&other, "", 8))] {
            let before = copies.count("tasks");
            assert!(copies.again("a", wrong).is_err());
            assert_eq!(copies.count("tasks"), before);
        }
        let task = copies.again("a", Some(taken(&copy, "Another reason.", 9))).unwrap();
        assert_eq!(copies.saved(&task).as_ref(), Some(&saved));
        assert_eq!((&task.copy, task.child.as_ref().unwrap().turn), (&first.copy, turn));
        assert!(copies.tree.store.in_place("a").unwrap());
        assert!(copies.holds("a", "in-copy-1", turn) && !copies.holds("a", "folder", turn));
        copies.at_home("a", &copy, "a");
    }
    copies.give("top", &folder(), "b", None);
    copies.tree.keep_sessions();
    copies.tree.end("b", &TurnState::Done);
    assert!(copies.again("b", Some(taken(&other, "", 8))).is_err());
    assert_eq!(copies.again("b", None).unwrap().copy, None);
    assert!(copies.holds("b", "folder", 2));
    copies.tree.end("a", &TurnState::Done);
    let away = "UPDATE threads SET cwd='/elsewhere',copy_id=NULL WHERE id='a'";
    copies.tree.store.conn.execute(away, []).unwrap();
    assert!(copies.again("a", None).is_err());
    copies.tree.close();
}

#[test]
fn a_task_that_waited_starts_in_its_copy_or_goes_on_waiting() {
    let copies = Copies::new("copies-waits");
    let store = &copies.tree.store;
    observe_copy_commits(store);
    let mut request = copies.tree.request("top", 2, &TaskReport::Each);
    request.assignments[1].after = vec![1];
    let options = LaunchCopy {
        base_ref: Some("HEAD".into()),
        ..LaunchCopy::default()
    };
    let later = |copy: Option<ChosenCopy>| DelegatePlan::Waits {
        access: DelegateAccess::Parent,
        mode: "full-access".into(),
        tools: crate::store::DelegateTools::None,
        allowed: true,
        why: None,
        copy: copy.map(Box::new),
    };
    request.assignments[1].workspace = Some(LaunchWorkspace::Copy(Box::new(options.clone())));
    "moved".clone_into(&mut request.key);
    let moved = [plan("e", None, None), later(None)];
    let moved = copies.begin(&request, &folder(), &moved).unwrap().remove(1);
    assert_eq!(moved.copy, None);
    copies.tree.end("e", &TurnState::Done);
    let due = store.due_task(&moved.id).unwrap().unwrap();
    assert_eq!(due.assignment.workspace, Some(LaunchWorkspace::Root { folder: None }));
    let unasked = plan("f", None, Some(taken(&copies.made("copy-0", "top"), "", 7)));
    assert!(store.begin_waiting(&moved.id, &unasked, 19, PROJECT_LIMIT).is_err());
    let shares = plan("f", None, None);
    assert!(
        store
            .begin_waiting(&moved.id, &shares, 19, PROJECT_LIMIT)
            .unwrap()
            .is_some()
    );
    copies.tree.end("f", &TurnState::Done);
    request.assignments[1].workspace = None;
    "waits".clone_into(&mut request.key);
    let chosen = ChosenCopy {
        root: copy_root(),
        options: options.clone(),
        why: Some("Because.".into()),
    };
    let plans = [plan("a", None, None), later(Some(chosen))];
    let begun = copies.begin(&request, &folder(), &plans).unwrap().remove(1);
    let decided = TaskCopy {
        alternative: None,
        preparing: false,
        made: None,
        why: Some("Because.".into()),
        left_out: Vec::new(),
    };
    assert_eq!(begun.copy.as_deref(), Some(&decided));
    let (receipt, same) = store.prior_group(&request).unwrap().unwrap();
    assert!(same, "what was decided is no part of the request");
    let said = &receipt.tasks[1].outcome;
    assert!(matches!(said, DelegateOutcome::Waits { copy: Some(copy), .. } if **copy == decided));
    let waiting = begun.id;
    copies.tree.end("a", &TurnState::Done);
    let due = store.due_task(&waiting).unwrap().unwrap();
    assert_eq!(due.assignment.workspace, Some(LaunchWorkspace::Copy(Box::new(options))));
    assert_eq!(due.copy_root, Some(copy_root()));
    let before = copies.saved(&due.task);
    store.take_changed_waits().unwrap();
    let preparing = [waiting.clone()].into();
    let none = Default::default();
    let queued = || store.project_capacity("p", 1).unwrap().queued;
    store.set_preparing_copies(&preparing, &none).unwrap();
    let changed = store.take_changed_waits().unwrap();
    assert_eq!(changed.len(), 1);
    assert!(changed[0].1.copy.as_ref().unwrap().preparing);
    assert_eq!(copies.saved(&changed[0].1), before);
    assert_eq!(queued(), 1);
    for (rest, expected) in [(&preparing, 0), (&none, 1)] {
        store.set_preparing_copies(&preparing, rest).unwrap();
        assert_eq!(queued(), expected);
        let events = store.take_changed_waits().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.id, waiting);
        store.set_preparing_copies(&preparing, rest).unwrap();
        assert!(store.take_changed_waits().unwrap().is_empty());
    }
    assert!(
        store
            .begin_waiting(&waiting, &plan("b", None, None), 20, PROJECT_LIMIT)
            .is_err()
    );
    let another = copies.made("copy-1", "a");
    let begin = |copy: &ProjectCopy| {
        let plan = plan("b", None, Some(taken(copy, "Because.", 7)));
        store.begin_waiting(&waiting, &plan, 21, PROJECT_LIMIT)
    };
    assert!(begin(&another).is_err());
    store
        .conn
        .execute(
            "INSERT INTO project_folders(project,path,identity,main) VALUES ('p','/other','other',0)",
            [],
        )
        .unwrap();
    let (mut request, mut wrong) = copies.unheld("wrong-source");
    request.folder = Some("/other".into());
    wrong.source = CopyFolder {
        path: "/other".into(),
        identity: "other".into(),
    };
    store.save_task_copy(&request, &wrong, "top").unwrap();
    assert!(begin(&wrong).is_err());
    require_normal_sync(store);
    assert!(copies.tree.summary(&waiting).waits_to_start());
    assert_eq!(copies.count("threads WHERE id='b'"), 0);
    let copy = copies.made("copy-2", "top");
    let (_, task) = begin(&copy).unwrap().unwrap();
    require_durable_copy_commit(store, &copy);
    let claimed = task.copy.unwrap();
    assert!(!claimed.preparing);
    assert_eq!(claimed.made.unwrap(), (&copy).into());
    assert_eq!(copies.count("preparing_task_copies"), 0);
    copies.at_home("b", &copy, "b");
    let mut shares = copies.tree.request("top", 2, &TaskReport::Each);
    shares.assignments[1].after = vec![1];
    let shares = copies.begin(&shares, &folder(), &[plan("c", None, None), later(None)]);
    let shares = shares.unwrap().remove(1).id;
    copies.tree.end("c", &TurnState::Done);
    let unasked = plan("d", None, Some(taken(&copies.made("copy-3", "top"), "Because.", 7)));
    assert!(store.begin_waiting(&shares, &unasked, 22, PROJECT_LIMIT).is_err());
    assert!(
        store
            .begin_waiting(&shares, &plan("d", None, None), 22, PROJECT_LIMIT)
            .unwrap()
            .is_some()
    );
    assert!(store.in_place("b").unwrap());
    copies.tree.close();
}

#[test]
fn delegates_in_their_own_copies_and_in_the_folder_talk_to_each_other() {
    let copies = Copies::new("copies-discussion");
    let store = &copies.tree.store;
    let copy = copies.made("copy-1", "top");
    let mut request = copies.tree.request("top", 2, &TaskReport::Group);
    request.messages = true;
    let plans = [plan("a", None, Some(taken(&copy, "", 1))), plan("b", None, None)];
    let group = copies.begin(&request, &folder(), &plans).unwrap().remove(0).group;
    let scope = |thread: &str| DiscussionScope {
        sender: TaskChild {
            thread: thread.into(),
            turn: 1,
        },
        parent: "top".into(),
        group: group.clone(),
    };
    let own = working(&copy);
    let page = |thread: &str, folder: &CheckedFolder| store.discussion(&scope(thread), folder).unwrap();
    for (thread, folder) in [("top", &folder()), ("a", &own), ("b", &folder())] {
        let page = page(thread, folder).unwrap();
        let members: Vec<_> = page.members.iter().map(|member| member.thread.as_str()).collect();
        assert_eq!((members, page.open), (vec!["a", "b"], true), "{thread}");
    }
    for (thread, folder) in [("top", &own), ("a", &folder()), ("b", &own)] {
        assert!(page(thread, folder).is_none(), "{thread}");
    }
    let post = NewTaskMessage {
        group: None,
        key: "hello".into(),
        to: "b".into(),
        text: "Which file?".into(),
        kind: Default::default(),
        reply_to: None,
    };
    let (sent, _) = store.post_message(&scope("a"), &own, &post).unwrap();
    assert!(matches!(sent, PostResult::Sent(_)));
    assert_eq!(page("b", &folder()).unwrap().messages.len(), 1);
    store
        .conn
        .execute("UPDATE threads SET cwd='/elsewhere' WHERE id='top'", [])
        .unwrap();
    assert!(page("a", &own).is_none() && page("b", &folder()).is_none());
    copies.tree.close();
}

#[test]
fn a_child_made_independent_keeps_its_copy_and_all_the_work_it_gave_there() {
    let copies = Copies::new("copies-promoted");
    let store = &copies.tree.store;
    let copy = copies.made("copy-1", "top");
    let own = working(&copy);
    let first = copies.give("top", &folder(), "a", Some(taken(&copy, "", 1)));
    let below = copies.give("a", &own, "b", None);
    copies.give("b", &own, "c", None);
    store
        .conn
        .execute("UPDATE threads SET mode='full-access' WHERE mode IS NULL", [])
        .unwrap();
    let independent = |child: &str, task: &TaskSummary| {
        assert!(!store.promote(child, &task.id).unwrap().is_empty());
        let query = "SELECT cwd||' '||folder_id FROM promotions WHERE child_thread=?1";
        assert_eq!(copies.tree.text(query, child), format!("{} {}", own.cwd, own.identity));
        assert!(copies.holds(child, &own.identity, 1) && !copies.holds(child, "folder", 1));
        for thread in ["a", "b", "c"] {
            copies.at_home(thread, &copy, "a");
        }
    };
    independent("a", &first);
    assert!(store.threads_above("a").unwrap().is_empty());
    assert_eq!(store.threads_above("c").unwrap(), ["b", "a"]);
    assert!(store.in_place("b").unwrap() && store.in_place("c").unwrap());
    independent("b", &below);
    assert_eq!(copies.count("threads WHERE copy_id='copy-1'"), 1);
    copies.tree.close();
}

#[test]
fn a_shared_copy_holds_a_delegate_below_its_owner_or_without_one_below_an_independent_thread() {
    const SHARE: [&str; 4] = ["a", "b", "c", "d"];
    for independent in 0..8_u8 {
        let copies = Copies::new("copies-ownerless");
        let store = &copies.tree.store;
        let copy = copies.made("copy-1", "top");
        let own = working(&copy);
        copies.give("top", &folder(), "a", Some(taken(&copy, "", 1)));
        let tasks: Vec<_> = SHARE
            .windows(2)
            .map(|pair| copies.give(pair[0], &own, pair[1], None))
            .collect();
        store
            .conn
            .execute("UPDATE threads SET mode='full-access' WHERE mode IS NULL", [])
            .unwrap();
        let alone = |level: usize| level > 0 && independent & (1 << (level - 1)) != 0;
        for level in (1..SHARE.len()).filter(|level| alone(*level)) {
            assert!(!store.promote(SHARE[level], &tasks[level - 1].id).unwrap().is_empty());
        }
        let mut replaced = folders(&copy);
        replaced[0].identity = "another".into();
        for moved in 0..16_u8 {
            store.conn.execute_batch("SAVEPOINT here").unwrap();
            let away = |level: usize| moved & (1 << level) != 0;
            for (_, thread) in SHARE.iter().enumerate().filter(|(level, _)| away(*level)) {
                let change = "UPDATE threads SET cwd='/elsewhere',copy_id=NULL WHERE id=?1";
                store.conn.execute(change, [thread]).unwrap();
            }
            let (mut owned, mut held) = (true, false);
            for (level, thread) in SHARE.iter().enumerate() {
                owned = owned && !away(level);
                held = owned || away(0) && !away(level) && (held || alone(level));
                if away(level) {
                    continue;
                }
                let case = format!("{thread}, independent {independent:b}, moved {moved:b}");
                let matches = |folders: &[Folder]| store.catalog_folder_matches(thread, folders);
                assert_eq!(matches!(matches(&folders(&copy)), Ok(true)), held, "{case}");
                assert!(!matches!(matches(&replaced), Ok(true)), "{case}");
            }
            store.conn.execute_batch("ROLLBACK TO here; RELEASE here").unwrap();
        }
        copies.tree.close();
    }
}

#[test]
fn the_files_of_a_task_are_named_from_its_copy_and_meet_only_what_is_in_it() {
    let copies = Copies::new("copies-files");
    let store = &copies.tree.store;
    let copy = copies.made("copy-1", "top");
    let nested = copies.made("copy-2", "top");
    let own = working(&copy);
    copies.give("top", &folder(), "a", Some(taken(&copy, "", 1)));
    copies.give("top", &folder(), "b", None);
    let expected = |giver: &str, given_from: &str, copy: Option<&ProjectCopy>, file: &str| {
        let query = "SELECT id FROM tasks WHERE child_thread=?1";
        let task = copies.tree.text(query, "a");
        store.conn.execute_batch("SAVEPOINT here").unwrap();
        let place = "UPDATE threads SET cwd=?1 WHERE id=?2";
        store.conn.execute(place, [given_from, giver]).unwrap();
        let place = "UPDATE tasks SET copy=iif(?1 IS NULL,NULL,json_set(copy,'$.copy_path',?1)) WHERE id=?2";
        let path = copy.map(|copy| &copy.working.path);
        store.conn.execute(place, params![path, task]).unwrap();
        store.expect_files(giver, &task, &[file.into()]).unwrap();
        let files = copies.tree.text("SELECT files FROM tasks WHERE id=?1", &task);
        store.conn.execute_batch("ROLLBACK TO here; RELEASE here").unwrap();
        serde_json::from_str::<[String; 1]>(&files).unwrap().concat()
    };
    let below = format!("{}/docs", own.cwd);
    let second = &nested.working.path;
    for (giver, given_from, copy, file, full) in [
        ("top", "/work", None, "src/one.rs", "/work/src/one.rs".into()),
        (
            "top",
            "/work",
            Some(&copy),
            "src/one.rs",
            format!("{}/src/one.rs", own.cwd),
        ),
        (
            "top",
            "/work",
            Some(&copy),
            "/work/src/one.rs",
            format!("{}/src/one.rs", own.cwd),
        ),
        ("top", "/work", Some(&copy), ".", own.cwd.clone()),
        ("top", "/work", Some(&copy), "/etc/one", "/etc/one".into()),
        (
            "top",
            "/work/docs",
            Some(&copy),
            "one.md",
            format!("{}/docs/one.md", own.cwd),
        ),
        (
            "top",
            "/work/docs",
            Some(&copy),
            "../one.rs",
            format!("{}/one.rs", own.cwd),
        ),
        (
            "top",
            &own.cwd,
            Some(&nested),
            "src/one.rs",
            format!("{second}/src/one.rs"),
        ),
        ("top", &below, Some(&nested), "one.md", format!("{second}/docs/one.md")),
        ("top", &below, Some(&nested), "/work/one.md", "/work/one.md".into()),
    ] {
        assert_eq!(expected(giver, given_from, copy, file), full, "{given_from} {file}");
    }
    let edit = |thread: &str, path: &str| {
        store.files_edited(thread, 1, &[path.into()], 13).unwrap();
        store.note_overlaps(thread, 1).unwrap();
    };
    let row = |child: &str| store.task_for_child(child).unwrap().unwrap().1;
    edit("a", "src/one.rs");
    edit("b", "src/one.rs");
    assert!(row("a").overlaps.is_empty() && row("b").overlaps.is_empty());
    assert_eq!(store.task_files("a", 1).unwrap().reported, ["src/one.rs"]);
    let shared = format!("{}/src/one.rs", own.cwd);
    edit("b", &shared);
    assert_eq!(row("a").overlaps[0].files, ["src/one.rs"]);
    assert_eq!(row("b").overlaps[0].files, [shared]);
    copies.tree.close();
}

#[test]
fn what_a_delegate_in_a_copy_changes_is_compared_in_that_copy_alone() {
    let copies = Copies::new("copies-changes");
    let store = &copies.tree.store;
    let copy = copies.made("copy-1", "top");
    let own = working(&copy);
    let first = copies.give("top", &folder(), "a", Some(taken(&copy, "", 1)));
    copies.give("a", &own, "b", None);
    copies.give("b", &own, "c", None);
    copies.give("top", &folder(), "d", None);
    store
        .conn
        .execute("UPDATE threads SET mode='full-access' WHERE mode IS NULL", [])
        .unwrap();
    let compared = |thread: &str| {
        let target = store.change_target(thread, 1).unwrap().unwrap();
        assert_eq!(target.project, "p", "{thread}");
        let folders: Vec<_> = target
            .scope
            .folders
            .into_iter()
            .map(|folder| (folder.path, folder.identity))
            .collect();
        let apart = target.scope.excluded.len() + target.scope.excluded_identities.len();
        (target.scope.cwd, folders, apart)
    };
    let whole = |folder: &CheckedFolder| vec![(folder.cwd.clone(), folder.identity.clone())];
    let in_copy = (own.cwd.clone(), whole(&own), 0);
    let in_folder = (folder().cwd, whole(&folder()), 2);
    for independent in [false, true] {
        for thread in ["a", "b", "c"] {
            assert_eq!(compared(thread), in_copy, "{thread} {independent}");
        }
        for thread in ["top", "d"] {
            assert_eq!(compared(thread), in_folder, "{thread} {independent}");
        }
        if !independent {
            assert!(!store.promote("a", &first.id).unwrap().is_empty());
        }
    }
    store
        .conn
        .execute("UPDATE project_folders SET identity='another'", [])
        .unwrap();
    for thread in ["a", "b", "c"] {
        assert_eq!(compared(thread), (own.cwd.clone(), Vec::new(), 0), "{thread}");
    }
    let started = "DELETE FROM promotions; DELETE FROM tasks WHERE child_thread='a'";
    store.conn.execute_batch(started).unwrap();
    let alone = store.change_target("a", 1).unwrap().unwrap();
    assert!(!alone.compared);
    assert_ne!(
        alone.scope.folders.first().map(|folder| &folder.path),
        Some(&folder().cwd)
    );
    copies.tree.close();
}

#[test]
fn what_changed_in_a_copy_is_the_childs_work_only_while_no_other_thread_was_there() {
    let copies = Copies::new("copies-alone");
    let store = &copies.tree.store;
    let copy = copies.made("copy-1", "top");
    copies.give("top", &folder(), "a", Some(taken(&copy, "", 1)));
    copies.give("top", &folder(), "b", None);
    let done = "UPDATE turns SET state='done',ended_at=20 WHERE thread_id IN ('a','b')";
    store.conn.execute(done, []).unwrap();
    let compared = "INSERT INTO turn_changes(turn_id,project,incomplete,files,base,compared_at)
        SELECT id,'p',0,'[{\"path\":\"one.md\",\"kind\":\"added\",\"detail\":\"text\"}]',?2,21 FROM turns WHERE thread_id=?1";
    store.conn.execute(compared, ["a", &copy.working.path]).unwrap();
    store.conn.execute(compared, ["b", "/work"]).unwrap();
    let alone = |child: &str| {
        let changes = store.task_for_child(child).unwrap().unwrap().1.changes.unwrap();
        assert_eq!(changes.unattributed, ["one.md"], "{child}");
        assert_eq!(store.task_files(child, 1).unwrap().unattributed, ["one.md"], "{child}");
        changes.alone
    };
    assert_eq!((alone("a"), alone("b")), (true, false));
    let here = &copy.working.path;
    for (cwd, created, expected) in [
        (here.clone(), 1, false),
        (format!("{here}/docs"), 21, false),
        (here.clone(), 22, true),
        (format!("{here}-two"), 1, true),
        ("/work".into(), 1, true),
    ] {
        let there = "UPDATE threads SET cwd=?1,created_at=?2 WHERE id='b'";
        store.conn.execute(there, params![cwd, created]).unwrap();
        assert_eq!(alone("a"), expected, "{cwd} {created}");
    }
    copies.tree.close();
}

mod removal {
    use super::super::lookups::{bounded, steps};
    use super::*;
    use crate::project::copies::removal::Outcome;
    use crowbar_protocol::lever::{COPY_REMOVED, ReviewCopies};

    fn attached(copies: &Copies, id: &str, child: &str) -> TaskSummary {
        let (request, mut copy) = copies.unheld(id);
        copy.from.push(copy.source.clone());
        copies.tree.store.save_task_copy(&request, &copy, "top").unwrap();
        copies.give("top", &folder(), child, Some(taken(&copy, "", 1)))
    }

    #[test]
    fn only_the_giver_can_propose_a_finished_task_and_its_history_survives_removal() {
        let copies = Copies::new("copies-retained");
        let task = attached(&copies, "c-note", "a");
        let store = &copies.tree.store;
        let target = ReviewCopies::Task { task: task.id.clone() };
        let group = ReviewCopies::Group {
            group: task.group.clone(),
        };
        let project = ReviewCopies::Project {
            project: "p".into(),
            before: None,
        };
        let direct = ReviewCopies::Copy {
            project: "p".into(),
            id: "c-note".into(),
        };
        for choice in [target.clone(), group.clone(), project.clone(), direct.clone()] {
            let current = store.removal_plan(choice.clone(), None).unwrap();
            assert!(current.review.copies[0].blocked.as_ref().unwrap().contains("turn"));
            assert!(store.begin_removal(&current, None, &["seal".into()]).is_err());
            assert!(store.removal_plan(choice, Some("a")).is_err());
        }
        copies.tree.end("a", &TurnState::Done);
        let listed = store.removal_plan(project.clone(), None).unwrap();
        assert_eq!(listed.review.copies[0].used_by.as_ref().unwrap().thread, "a");
        assert!(store.begin_removal(&listed, None, &["seal".into()]).is_err());
        for choice in [project.clone(), direct.clone()] {
            assert!(store.removal_plan(choice, Some("top")).is_err());
        }
        for choice in [target.clone(), group.clone()] {
            let plan = store.removal_plan(choice, Some("top")).unwrap();
            assert_eq!(plan.review.copies[0].blocked, None);
            assert!(store.begin_removal(&plan, Some("a"), &["seal".into()]).is_err());
        }
        let plan = store.removal_plan(group.clone(), Some("top")).unwrap();
        let intent = store.begin_removal(&plan, Some("top"), &["seal".into()]).unwrap();
        assert_eq!(store.interrupted_removals().unwrap().pending, intent);
        assert!(store.begin_removal(&plan, Some("top"), &["seal".into()]).is_err());
        assert!(store.managed_copy("p", "c-note").is_err());
        assert!(store.check_kept_copy("a").is_err());
        store.settle_removals(&intent, &[Outcome::Interrupted]).unwrap();
        assert_eq!(store.interrupted_removals().unwrap().pending, intent);
        let changed = store.settle_removals(&intent, &[Outcome::Removed]).unwrap();
        assert_eq!(changed.threads.into_iter().collect::<Vec<_>>(), ["a", "top"]);
        assert!(store.interrupted_removals().unwrap().pending.is_empty());
        assert!(store.removal_plan(project, None).unwrap().review.copies.is_empty());
        assert!(store.removal_plan(group, None).is_err());
        assert_eq!(store.check_kept_copy("a").unwrap_err().message(), COPY_REMOVED);
        assert!(store.check_kept_copy("top").is_ok());
        let history = store.get_thread_turns("a", 1, 1).unwrap().unwrap();
        assert!(history.copy.unwrap().copy_removed);
        assert_eq!(history.turns.len(), 1);
        let summary = store.list_threads().unwrap().into_iter().find(|t| t.id == "a").unwrap();
        assert!(summary.copy.unwrap().copy_removed);
        let saved = store.group_tasks("top", &task.group).unwrap().remove(0);
        assert!(saved.copy.unwrap().made.unwrap().copy_removed);
        assert!(store.copy_plan(&copies.unheld("c-note").0).is_err());
        copies.tree.close();
    }

    #[test]
    fn finding_a_background_command_before_a_removal_takes_the_same_steps_in_a_long_thread() {
        let measured = |acts: i64| {
            let copies = Copies::new("copies-long");
            let task = attached(&copies, "c-long", "a");
            let store = &copies.tree.store;
            copies.tree.end("a", &TurnState::Done);
            store
                .conn
                .execute_batch(&format!(
                    "INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at) VALUES ('a',2,'Next','done',1,2);
                     INSERT INTO acts (id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
                     VALUES ('first','a',1,'last','execute','Run','background',1);
                     WITH RECURSIVE n(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM n WHERE n<{acts})
                     INSERT INTO acts (id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
                     SELECT 'act-'||n,'a',2,'call-'||n,'read','Read','done',n FROM n;"
                ))
                .unwrap();
            let target = ReviewCopies::Group { group: task.group };
            let (steps, plan) = steps(store, || store.removal_plan(target, None).unwrap());
            assert!(plan.review.copies[0].blocked.as_ref().unwrap().contains("command"));
            copies.tree.close();
            steps
        };
        bounded("background command", measured(500), measured(5000));
    }

    #[test]
    fn checking_for_a_return_before_removal_does_not_scan_finished_messages() {
        let measured = |messages: i64| {
            let copies = Copies::new("copies-return-history");
            let task = attached(&copies, "c-back", "a");
            copies.tree.end("a", &TurnState::Done);
            let store = &copies.tree.store;
            let plan = store.removal_plan(ReviewCopies::Task { task: task.id }, None).unwrap();
            let copy = &plan.review.copies[0].copy;
            store
                .conn
                .execute_batch(&format!(
                    "WITH RECURSIVE n(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM n WHERE n<={messages})
                     INSERT INTO turns(thread_id,turn_number,message,state,created_at,ended_at,delegate)
                     SELECT 'top',n,'Check','done',1,2,json_object('saved',
                         json_object('members',json_array(json_object('continue_child','a')))) FROM n;
                     INSERT INTO queued(id,thread_id,turn_number,text,state,created_at,delegate)
                     SELECT 'old-'||turn_number,thread_id,turn_number,message,'dropped',1,delegate FROM turns
                     WHERE thread_id='top' AND turn_number>1;"
                ))
                .unwrap();
            let (missing, selected) = steps(store, || store.selected_for_return(copy).unwrap());
            assert!(!selected);
            store
                .conn
                .execute(
                    "UPDATE queued SET state='queued' WHERE id=?1",
                    [format!("old-{}", messages + 1)],
                )
                .unwrap();
            let (present, selected) = steps(store, || store.selected_for_return(copy).unwrap());
            assert!(selected);
            copies.tree.close();
            (missing, present)
        };
        let (short, long) = (measured(500), measured(5000));
        bounded("no selected return", short.0, long.0);
        bounded("selected return", short.1, long.1);
    }

    #[test]
    fn access_in_a_persons_copy_uses_the_working_folder() {
        let copies = Copies::new("copies-access-direct");
        let store = &copies.tree.store;
        let (request, copy) = copies.unheld("c-direct");
        store.save_copy(&request, &copy).unwrap();
        store
            .conn
            .execute(
                "UPDATE threads SET cwd=?1,copy_id=?2,baseline_instance='one',baseline='read-only' WHERE id='top'",
                params![copy.working.path, copy.id],
            )
            .unwrap();
        let folders = store.instance_access_folders("one").unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].source, copy.working.path);
        copies.tree.close();
    }

    #[test]
    fn access_follows_the_new_working_folder_after_moving_out_of_a_removed_copy() {
        let copies = Copies::new("copies-access-move");
        let task = attached(&copies, "c-original", "a");
        let store = &copies.tree.store;
        copies.tree.end("a", &TurnState::Done);
        let target = ReviewCopies::Group { group: task.group };
        let plan = store.removal_plan(target, None).unwrap();
        let cwd = &plan.review.copies[0].copy.working.path;
        begin_thread(store, "b", "Other");
        copies.tree.end("b", &TurnState::Done);
        store.conn.execute(
            "UPDATE threads SET cwd='/work',access_cwd=?1,baseline_instance='one',baseline='workspace-write',mode='workspace-write' WHERE id='b'",
            [cwd],
        ).unwrap();
        let intent = store.begin_removal(&plan, None, &["seal".into()]).unwrap();
        store.settle_removals(&intent, &[Outcome::Removed]).unwrap();
        let folders = store.instance_access_folders("one").unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].folder, "/work");
        assert_eq!(folders[0].source, "/work");
        store
            .conn
            .execute_batch("UPDATE threads SET access_cwd=cwd, cwd='/renamed' WHERE id='b'")
            .unwrap();
        let folders = store.instance_access_folders("one").unwrap();
        assert_eq!(folders[0].folder, "/renamed");
        assert_eq!(folders[0].source, "/renamed");
        copies.tree.close();
    }

    #[test]
    fn access_saves_leave_removed_copies_and_their_subfolder_history_alone() {
        let copies = Copies::new("copies-access");
        let task = attached(&copies, "c-access", "a");
        let store = &copies.tree.store;
        copies.tree.end("a", &TurnState::Done);
        let target = ReviewCopies::Group { group: task.group };
        let plan = store.removal_plan(target.clone(), None).unwrap();
        let cwd = &plan.review.copies[0].copy.working.path;
        begin_thread(store, "b", "Other");
        copies.tree.end("b", &TurnState::Done);
        store
            .conn
            .execute("UPDATE threads SET cwd=?1 WHERE id='b'", [format!("{cwd}/sub")])
            .unwrap();
        store
            .conn
            .execute_batch("UPDATE threads SET baseline_instance='one',baseline='read-only' WHERE id IN ('a','b')")
            .unwrap();
        let folders = store.instance_access_folders("one").unwrap();
        assert_eq!(folders.len(), 2);
        assert!(folders.iter().any(|f| f.folder == *cwd && f.source == "/work"));
        assert!(
            folders
                .iter()
                .any(|f| f.folder == format!("{cwd}/sub") && f.source == "/work/sub")
        );
        let plan = store.removal_plan(target, None).unwrap();
        let intent = store.begin_removal(&plan, None, &["seal".into()]).unwrap();
        store.settle_removals(&intent, &[Outcome::Removed]).unwrap();
        assert!(store.instance_access_folders("one").unwrap().is_empty());
        assert!(
            store
                .keep_instance_access(&["one".into()], &Default::default())
                .unwrap()
        );
        copies.tree.close();
    }

    #[test]
    fn mismatched_copy_records_block_their_whole_batch_but_leave_an_unrelated_recovery_intact() {
        let copies = Copies::new("copies-recovery-batches");
        let store = &copies.tree.store;
        let plans = [("c-first", "a"), ("c-second", "b")].map(|(id, child)| {
            let copy = copies.made(id, "top");
            plan(child, None, Some(taken(&copy, "", 1)))
        });
        let request = copies.tree.request("top", 2, &TaskReport::Each);
        let tasks = copies.begin(&request, &folder(), &plans).unwrap();
        copies.tree.end("a", &TurnState::Done);
        copies.tree.end("b", &TurnState::Done);
        let team = ReviewCopies::Group {
            group: tasks[0].group.clone(),
        };
        let review = store.removal_plan(team.clone(), None).unwrap();
        assert_eq!(review.review.copies.len(), 2);
        let (request, copy) = copies.unheld("c-separate");
        store.save_copy(&request, &copy).unwrap();
        let separate = ReviewCopies::Copy {
            project: copy.project,
            id: copy.id,
        };
        let other = store.removal_plan(separate, None).unwrap();
        let pending = store.begin_removal(&other, None, &["seal".into()]).unwrap();
        let details = serde_json::to_value(copies.unheld("c-first").1).unwrap();
        let set = |value: &serde_json::Value| {
            store
                .conn
                .execute(
                    "UPDATE project_copies SET details=?1 WHERE id='c-first'",
                    [value.to_string()],
                )
                .unwrap();
        };
        for (field, value) in [
            ("/id", "c-second"),
            ("/key", "c-other"),
            ("/project", "other"),
            ("/working/path", "/unrelated/c-first"),
            ("/working/identity", "folder"),
            ("/source/path", "relative"),
            ("/source/path", "/work/../other"),
            ("/source/path", "/"),
            ("/source/identity", "changed"),
        ] {
            let mut mismatched = details.clone();
            *mismatched.pointer_mut(field).unwrap() = value.into();
            set(&mismatched);
            assert!(store.removal_plan(team.clone(), None).is_err(), "{field}");
        }
        set(&details);
        store
            .begin_removal(&review, None, &["one".into(), "two".into()])
            .unwrap();
        let recovered = store.interrupted_removals().unwrap();
        assert!(!recovered.held);
        assert_eq!(recovered.pending.len(), 3);
        store
            .conn
            .execute(
                "UPDATE project_copies SET setup=json_set(setup,'$.removing.automatic',json('true')) WHERE id='c-first'",
                [],
            )
            .unwrap();
        let recovered = store.interrupted_removals().unwrap();
        assert!(recovered.held);
        assert_eq!(recovered.pending, pending);
        store
            .conn
            .execute(
                "UPDATE project_copies SET setup=json_remove(setup,'$.removing.automatic') WHERE id='c-first'",
                [],
            )
            .unwrap();
        let mut mismatched = details.clone();
        mismatched["working"]["path"] = "/unrelated/c-first".into();
        set(&mismatched);
        let recovered = store.interrupted_removals().unwrap();
        assert!(recovered.held);
        assert_eq!(recovered.pending, pending);
        copies.tree.close();
    }

    #[test]
    fn a_restart_releases_a_finished_copy_after_interrupted_activity_or_uncertain_delivery() {
        for pending in [
            "INSERT INTO acts(id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
             VALUES ('act','b',1,'tool','command','Build','working',1)",
            "INSERT INTO subagents(id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
             VALUES ('agent','claude-code','b',1,'session','Check','working',1,1);
             INSERT INTO subagent_acts(id,subagent_id,thread_id,harness_call_id,kind,title,state,seq)
             VALUES ('act','agent','b','tool','command','Build','working',1)",
            "INSERT INTO queued(id,thread_id,turn_number,text,state,created_at)
             VALUES ('message','b',1,'Check','confirming',10)",
        ] {
            let mut copies = Copies::new("copies-after-restart");
            let task = attached(&copies, "c-shared", "a");
            copies.tree.end("a", &TurnState::Done);
            let target = ReviewCopies::Group { group: task.group };
            let store = &copies.tree.store;
            let original = store.removal_plan(target.clone(), None).unwrap();
            let cwd = &original.review.copies[0].copy.working.path;
            begin_thread(store, "b", "Other");
            store
                .conn
                .execute("UPDATE threads SET cwd=?1 WHERE id='b'", [cwd])
                .unwrap();
            store.conn.execute_batch(pending).unwrap();
            let active = store.removal_plan(target.clone(), None).unwrap();
            assert!(active.review.copies[0].blocked.is_some());
            copies.tree.reopen();
            let idle = copies.tree.store.removal_plan(target, None).unwrap();
            assert_eq!(idle.review.copies[0].blocked, None, "{pending}");
            copies.tree.close();
        }
    }

    #[test]
    fn a_return_chosen_after_review_holds_only_the_selected_teammates_copy() {
        let copies = Copies::new("copies-selected-return");
        let task = attached(&copies, "c-back", "a");
        copies.tree.end("a", &TurnState::Done);
        let store = &copies.tree.store;
        let review = store.removal_plan(ReviewCopies::Task { task: task.id }, None).unwrap();
        let (request, copy) = copies.unheld("c-other");
        store.save_copy(&request, &copy).unwrap();
        let other = store
            .removal_plan(
                ReviewCopies::Copy {
                    project: copy.project,
                    id: copy.id,
                },
                None,
            )
            .unwrap();
        let choice = serde_json::json!({
            "instance":"work", "model":"example", "effort":"high", "access":"parent",
            "saved":{"members":[
                {"role":"writer","target":{"instance":"work","model":"example","effort":"high"},"access":"parent"},
                {"role":"reviewer","target":{"instance":"work","model":"example","effort":"high"},"access":"parent","continue_child":"a"}
            ]}
        }).to_string();
        store
            .conn
            .execute(
                "INSERT INTO queued(id,thread_id,turn_number,text,state,created_at,delegate)
                 VALUES ('pick','top',1,'Check','queued',10,?1)",
                [&choice],
            )
            .unwrap();
        for state in ["queued", "steering", "confirming"] {
            store
                .conn
                .execute("UPDATE queued SET state=?1 WHERE id='pick'", [state])
                .unwrap();
            assert!(store.begin_removal(&review, None, &["seal".into()]).is_err(), "{state}");
        }
        store
            .conn
            .execute("UPDATE queued SET state='dropped' WHERE id='pick'", [])
            .unwrap();
        store.set_turn_delegate("top", 1, &choice).unwrap();
        assert!(store.begin_removal(&review, None, &["seal".into()]).is_err());
        let pending = store.begin_removal(&other, None, &["other".into()]).unwrap();
        assert_eq!(store.interrupted_removals().unwrap().pending, pending);
        copies.tree.end("top", &TurnState::Done);
        store.begin_removal(&review, None, &["seal".into()]).unwrap();
        copies.tree.close();
    }

    #[test]
    fn shared_subfolders_commands_waiting_tasks_and_new_turns_invalidate_a_review() {
        let copies = Copies::new("copies-reservations");
        let task = attached(&copies, "c-shared", "a");
        let store = &copies.tree.store;
        copies.tree.end("a", &TurnState::Done);
        let target = ReviewCopies::Group { group: task.group };
        let original = store.removal_plan(target.clone(), None).unwrap();
        assert_eq!(original.review.copies[0].blocked, None);
        let cwd = &original.review.copies[0].copy.working.path;
        begin_thread(store, "b", "Other");
        store
            .conn
            .execute("UPDATE threads SET cwd=?1 WHERE id='b'", [format!("{cwd}/sub")])
            .unwrap();
        let current = || store.removal_plan(target.clone(), None).unwrap();
        let blocked = |why: &str| {
            let active = current();
            assert!(
                active.review.copies[0].blocked.as_ref().unwrap().contains(why),
                "{active:?}"
            );
            assert!(store.begin_removal(&original, None, &["seal".into()]).is_err());
            assert!(store.begin_removal(&active, None, &["seal".into()]).is_err());
        };
        blocked("turn");
        copies.tree.end("b", &TurnState::Done);
        assert!(store.begin_removal(&original, None, &["seal".into()]).is_err());
        store
            .conn
            .execute_batch(
                "INSERT INTO acts(id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
            VALUES ('command','b',1,'run','command','Build','background',1);",
            )
            .unwrap();
        blocked("command");
        store
            .conn
            .execute_batch(
                "DELETE FROM acts;
                 INSERT INTO queued(id,thread_id,turn_number,text,state,created_at)
                 VALUES ('queued','b',1,'Use the copy','queued',12);",
            )
            .unwrap();
        blocked("message");
        store
            .conn
            .execute_batch("DELETE FROM queued; UPDATE tasks SET state='starting',ended_at=NULL;")
            .unwrap();
        blocked("waiting");
        store
            .conn
            .execute_batch("UPDATE tasks SET state='done',ended_at=22;")
            .unwrap();
        let plan = current();
        let intent = store.begin_removal(&plan, None, &["seal".into()]).unwrap();
        store.settle_removals(&intent, &[Outcome::Removed]).unwrap();
        assert_eq!(store.check_kept_copy("b").unwrap_err().message(), COPY_REMOVED);
        assert!(
            store
                .get_thread_turns("b", 1, 1)
                .unwrap()
                .unwrap()
                .copy
                .unwrap()
                .copy_removed
        );
        copies.tree.close();
    }

    #[test]
    fn the_copy_of_a_prerequisite_stays_while_its_dependent_is_waiting_to_start() {
        let copies = Copies::new("copies-prerequisite");
        let store = &copies.tree.store;
        let (asked, mut copy) = copies.unheld("c-before");
        copy.from.push(copy.source.clone());
        store.save_task_copy(&asked, &copy, "top").unwrap();
        let mut request = copies.tree.request("top", 2, &TaskReport::Each);
        request.assignments[1].after = vec![1];
        let later = DelegatePlan::Waits {
            access: DelegateAccess::Parent,
            mode: "full-access".into(),
            tools: crate::store::DelegateTools::None,
            allowed: true,
            why: None,
            copy: None,
        };
        let plans = [plan("a", None, Some(taken(&copy, "", 1))), later];
        let tasks = copies.begin(&request, &folder(), &plans).unwrap();
        copies.tree.end("a", &TurnState::Done);
        assert!(copies.tree.summary(&tasks[1].id).waits_to_start());
        let target = ReviewCopies::Task {
            task: tasks[0].id.clone(),
        };
        let held = store.removal_plan(target.clone(), None).unwrap();
        assert!(held.review.copies[0].blocked.as_ref().unwrap().contains("waiting"));
        assert!(store.begin_removal(&held, None, &["seal".into()]).is_err());
        store
            .begin_waiting(&tasks[1].id, &plan("b", None, None), 21, PROJECT_LIMIT)
            .unwrap()
            .unwrap();
        copies.tree.end("b", &TurnState::Done);
        assert!(
            store.removal_plan(target, None).unwrap().review.copies[0]
                .blocked
                .is_none()
        );
        copies.tree.close();
    }

    #[test]
    fn a_waiting_continuation_reserves_its_own_copy_across_groups() {
        let copies = Copies::new("copies-waiting-again");
        let store = &copies.tree.store;
        let first = attached(&copies, "c-resume", "a");
        copies.tree.keep_sessions();
        copies.tree.end("a", &TurnState::Done);
        let target = ReviewCopies::Task { task: first.id };
        let ready = store.removal_plan(target.clone(), None).unwrap();
        assert_eq!(ready.review.copies[0].blocked, None);
        let mut request = copies.tree.request("top", 2, &TaskReport::Each);
        request.assignments[1].after = vec![1];
        request.assignments[1].continue_child = Some("a".into());
        let later = DelegatePlan::Waits {
            access: DelegateAccess::Parent,
            mode: "full-access".into(),
            tools: crate::store::DelegateTools::None,
            allowed: true,
            why: None,
            copy: None,
        };
        let plans = [plan("b", None, None), later];
        let tasks = copies.begin(&request, &folder(), &plans).unwrap();
        assert!(copies.tree.summary(&tasks[1].id).waits_to_start());
        let held = store.removal_plan(target, None).unwrap();
        assert!(held.review.copies[0].blocked.as_ref().unwrap().contains("waiting"));
        assert!(store.begin_removal(&ready, None, &["seal".into()]).is_err());
        copies.tree.close();
    }
}

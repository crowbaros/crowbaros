use super::limits::task;
use super::*;
use crate::store::{CheckedFolder, DelegateGroup, DelegatePlan};
use crowbar_protocol::lever::DelegateAccess;

fn work(key: &str) -> DelegateGroup {
    let mut request = task();
    request.key = key.into();
    request.assignments[0].access = Some(DelegateAccess::Parent);
    request
}

fn give(store: &Store, child: &str, mode: &str) -> String {
    let plan = DelegatePlan::Parent {
        why: None,
        child: child.into(),
        name: "Example".into(),
        mode: mode.into(),
        own_mode: mode.into(),
        session_id: None,
        copy: None,
    };
    let folder = CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    };
    let (_, tasks) = store
        .begin_group(&work(child), &folder, &[plan], admission(true, 12))
        .unwrap();
    tasks[0].id.clone()
}

#[test]
fn every_access_records_who_chose_its_target_and_a_failure_carries_the_choice_on() {
    let target = |model: &str, access| crowbar_protocol::lever::TurnDelegate {
        access,
        instance: "work".into(),
        name: String::new(),
        model: model.into(),
        effort: "high".into(),
    };
    for access in [DelegateAccess::Parent, DelegateAccess::Commands] {
        let store = store_in_temp("who-chose");
        begin_thread(&store, "parent", "Check");
        let folder = CheckedFolder {
            cwd: "/tmp".into(),
            identity: "folder".into(),
        };
        let give = |child: &str, model: &str, by_person: bool| {
            let mut request = task();
            request.key = child.into();
            request.assignments[0].access = Some(access);
            request.assignments[0].model = model.into();
            let plan = if access == DelegateAccess::Parent {
                DelegatePlan::Parent {
                    why: None,
                    child: child.into(),
                    name: "Example".into(),
                    mode: "full-access".into(),
                    own_mode: "full-access".into(),
                    session_id: None,
                    copy: None,
                }
            } else {
                DelegatePlan::Limited {
                    carries_tools: false,
                    why: None,
                    access,
                    child: child.into(),
                    name: "Example".into(),
                    continuation_key: None,
                    session_id: None,
                }
            };
            store
                .begin_group(&request, &folder, &[plan], admission(by_person, 12))
                .unwrap();
            assert!(store.prior_group(&request).unwrap().unwrap().1);
            chose(&store, child)
        };
        let ends = |child: &str, state: &TurnState| {
            store.finish_turn(child, 1, state, None, 20).unwrap();
            store.finish_task(child, 1, 20).unwrap();
        };
        assert_eq!(give("own", "one", false), Some(false));
        ends("own", &TurnState::Failed);
        assert_eq!(store.standing_choices("parent", 1).unwrap(), []);
        assert_eq!(give("direct", "two", true), Some(true));
        assert_eq!(store.standing_choices("parent", 1).unwrap(), []);
        ends("direct", &TurnState::Failed);
        let standing = |turn| -> Vec<_> {
            let choices = store.standing_choices("parent", turn).unwrap();
            choices.into_iter().map(|(_, target)| target).collect()
        };
        assert_eq!(standing(1), [target("two", access)]);
        assert_eq!(standing(2), [target("two", access)], "it has yet to be reported");
        store
            .conn
            .execute("UPDATE task_groups SET delivery='held',on_hold=1", [])
            .unwrap();
        assert_eq!((standing(1).len(), standing(2).len()), (1, 1));
        assert_eq!(give("again", "two", false), Some(true));
        ends("again", &TurnState::Done);
        store.conn.execute("UPDATE tasks SET person_chose=NULL", []).unwrap();
        assert_eq!(give("unknown", "two", false), None);
        ends("unknown", &TurnState::Done);
        store.conn.execute("UPDATE tasks SET person_chose=0", []).unwrap();
        store
            .conn
            .execute("UPDATE turns SET delegate='{}' WHERE thread_id='parent'", [])
            .unwrap();
        assert_eq!(give("named", "three", false), Some(true));
        store.close().unwrap();
    }
}

fn chose(store: &Store, child: &str) -> Option<bool> {
    store
        .conn
        .query_row("SELECT person_chose FROM tasks WHERE child_thread=?1", [child], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn a_delegate_is_held_until_it_is_independent_and_is_never_a_restricted_session() {
    let store = store_in_temp("work-link");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Check");
    let id = give(&store, "child", "accept-edits");
    let link = store.delegate_link("child").unwrap().unwrap();
    assert_eq!((link.parent.as_str(), link.mode.as_str()), ("parent", "accept-edits"));
    assert!(link.works_beside() && link.same_folder);
    assert!(store.limited_session("child", &link.instance).unwrap().is_none());
    store
        .conn
        .execute("UPDATE threads SET cwd='/other' WHERE id='parent'", [])
        .unwrap();
    assert!(!store.delegate_link("child").unwrap().unwrap().same_folder);
    assert!(!store.promote("child", &id).unwrap().is_empty());
    assert!(store.delegate_link("child").unwrap().is_none());
    assert!(store.limited_session("child", &link.instance).unwrap().is_none());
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
        let links = store.take_delegates_to_keep().unwrap();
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
        self.give_in("/tmp", child, files);
    }

    fn give_in(&self, cwd: &str, child: &str, files: &[&str]) {
        let mut request = work(child);
        request.assignments[0].files = files.iter().map(|file| (*file).to_owned()).collect();
        let plan = DelegatePlan::Parent {
            why: None,
            child: child.into(),
            name: child.into(),
            mode: "full-access".into(),
            own_mode: "full-access".into(),
            session_id: None,
            copy: None,
        };
        let folder = CheckedFolder {
            cwd: cwd.into(),
            identity: "folder".into(),
        };
        self.store
            .begin_group(&request, &folder, &[plan], admission(true, 12))
            .unwrap();
        self.store.note_overlaps(child, 1).unwrap();
    }

    fn edits(&self, thread: &str, turn: u64, path: &str, at: i64) -> Vec<(String, u64)> {
        self.store.files_edited(thread, turn, &[path.into()], at).unwrap();
        self.store.note_overlaps(thread, turn).unwrap()
    }

    fn ends(&self, thread: &str, at: i64) {
        self.store.finish_turn(thread, 1, &TurnState::Done, None, at).unwrap();
        self.store.finish_task(thread, 1, at).unwrap();
        self.store.note_overlaps(thread, 1).unwrap();
    }

    fn compares(&self, thread: &str, files: &[&str]) {
        let ended = "SELECT max(ended_at) FROM turns WHERE thread_id=?1";
        let at = self.store.conn.query_row(ended, [thread], |row| row.get(0)).unwrap();
        self.compares_at(thread, files, at);
    }

    fn compares_at(&self, thread: &str, files: &[&str], at: i64) {
        let files: Vec<_> = files
            .iter()
            .map(|path| serde_json::json!({"path":path,"kind":"modified","detail":"text"}))
            .collect();
        self.store
            .conn
            .execute_batch(
                "INSERT OR IGNORE INTO projects(id,name) VALUES ('p','Example');
                 INSERT OR IGNORE INTO project_folders(project,path,identity,main) VALUES ('p','/tmp','folder',1);",
            )
            .unwrap();
        self.store
            .conn
            .execute(
                "INSERT INTO turn_changes(turn_id,project,files,file_count,incomplete,base,compared_at)
                 SELECT id,'p',?2,?3,0,'/tmp',?4 FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1",
                rusqlite::params![thread, serde_json::json!(files).to_string(), files.len() as i64, at],
            )
            .unwrap();
        let (turn, ..) = self.store.latest_turn(thread).unwrap().unwrap();
        self.store.note_overlaps(thread, turn).unwrap();
    }

    fn warnings(&self, child: &str) -> Vec<String> {
        let (_, task) = self.store.child_assignment(child, Some(1)).unwrap().unwrap();
        task.overlaps
            .iter()
            .map(crowbar_protocol::lever::TaskOverlap::warning)
            .collect()
    }

    fn files(&self, child: &str) -> serde_json::Value {
        serde_json::json!(self.store.task_files(child, 1).unwrap())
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
    assert_eq!(family.warnings("one"), ["src/a.rs also edited by “Task with two”."]);
    assert_eq!(family.warnings("two"), ["src/a.rs also edited by “Task with one”."]);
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
    let ended = family.store.finish_task("one", 1, 14).unwrap().finished().unwrap();
    let mut ready = ended.ready.unwrap();
    ready.tasks.push(ended.assignment.1.id);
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
            .map(|file| format!("{file} may also be changed by “Task with one”."))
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
        ["notes.md changed while “Task with two” worked too. Lever can’t tell who changed it."]
    );
    let files = serde_json::json!(family.store.task_files("one", 1).unwrap());
    assert_eq!(files["reported"], serde_json::json!(["a.rs"]));
    assert_eq!(files["unattributed"], serde_json::json!(["notes.md"]));
    assert_eq!(files["comparison"], "complete");
    family.close();
}

#[test]
fn a_child_in_a_subfolder_is_told_the_files_as_its_parent_named_them() {
    let family = Family::new("overlap-subfolder");
    family
        .store
        .conn
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES ('p','Example');
             INSERT INTO project_folders(project,path,identity,main) VALUES ('p','/work','folder',1);
             UPDATE threads SET cwd='/work/app',project_id='p',project_state='chosen' WHERE id='parent';",
        )
        .unwrap();
    family.give_in("/work/app", "one", &["src/a.rs"]);
    family.edits("one", 1, "src/a.rs", 13);
    family.edits("one", 1, "/work/shared/b.rs", 13);
    family.ends("one", 20);
    family.compares("one", &["app/src/a.rs", "app/notes.md"]);
    family
        .store
        .conn
        .execute("UPDATE turn_changes SET base='/work'", [])
        .unwrap();
    let files = serde_json::json!(family.store.task_files("one", 1).unwrap());
    assert_eq!(files["expected"], serde_json::json!(["src/a.rs"]));
    assert_eq!(files["reported"], serde_json::json!(["src/a.rs", "/work/shared/b.rs"]));
    assert_eq!(files["unattributed"], serde_json::json!(["notes.md"]));
    family.close();
}

#[test]
fn files_with_one_name_in_two_folders_are_not_one_file() {
    let family = Family::new("overlap-folders");
    family.store.create_turn("parent", "Go on", None, None, 6).unwrap();
    family.give("one", &[]);
    family.edits("one", 1, "README.md", 13);
    assert!(family.edits("parent", 2, "/other/README.md", 14).is_empty());
    assert!(family.warnings("one").is_empty());
    assert_eq!(family.edits("parent", 2, "/tmp/README.md", 15).len(), 1);
    family.close();
}

#[test]
fn a_child_expected_to_change_the_whole_folder_meets_every_other_one() {
    let family = Family::new("overlap-whole");
    family.give("one", &["."]);
    family.give("two", &["src/a.rs"]);
    family.give("three", &["."]);
    assert_eq!(
        family.warnings("two"),
        [
            "src/a.rs may also be changed by “Task with one”.",
            "src/a.rs may also be changed by “Task with three”."
        ]
    );
    assert!(
        family
            .warnings("three")
            .contains(&"This folder may also be changed by “Task with one”.".to_owned())
    );
    family.close();
}

#[test]
fn what_the_parent_changes_after_the_results_is_its_own() {
    let family = Family::new("overlap-correction");
    family.give("one", &[]);
    family.edits("one", 1, "a.md", 13);
    family.store.finish_turn("one", 1, &TurnState::Done, None, 14).unwrap();
    let ended = family.store.finish_task("one", 1, 14).unwrap().finished().unwrap();
    let mut ready = ended.ready.unwrap();
    ready.tasks.push(ended.assignment.1.id);
    family.compares("one", &["a.md", "b.md"]);
    let turn = family.store.begin_result_turn(&ready, "Results", 14).unwrap();
    family.edits("parent", turn, "a.md", 14);
    family
        .store
        .finish_turn("parent", turn, &TurnState::Done, None, 15)
        .unwrap();
    family.compares("parent", &["a.md", "b.md"]);
    for thread in ["one", "parent"] {
        assert!(family.store.shared_counts(thread, 1, 9).unwrap().is_empty(), "{thread}");
    }
    assert!(family.warnings("one").is_empty());
    family.close();
}

#[test]
fn an_edit_and_an_assignment_in_one_second_keep_their_order() {
    let family = Family::new("overlap-second");
    family.store.create_turn("parent", "Go on", None, None, 12).unwrap();
    family.edits("parent", 2, "a.md", 12);
    family.give("one", &["a.md"]);
    assert!(family.edits("one", 1, "a.md", 12).is_empty());
    assert!(family.warnings("one").is_empty());
    assert_eq!(family.edits("parent", 2, "a.md", 12).len(), 1);
    assert_eq!(family.warnings("one"), ["a.md also edited by the parent."]);
    family.close();
}

#[test]
fn an_independent_child_is_still_warned_about_the_folder_it_shares() {
    let family = Family::new("overlap-independent");
    family.give("one", &[]);
    family.give("two", &[]);
    let (_, task) = family.store.child_assignment("one", Some(1)).unwrap().unwrap();
    assert!(!family.store.promote("one", &task.id).unwrap().is_empty());
    family.edits("one", 1, "a.md", 13);
    assert_eq!(family.edits("two", 1, "a.md", 14).len(), 2);
    assert_eq!(family.warnings("two"), ["a.md also edited by “Task with one”."]);
    family.close();
}

#[test]
fn a_file_a_working_child_edited_before_the_other_began_is_still_shared() {
    let family = Family::new("overlap-earlier");
    family.give("one", &[]);
    family.edits("one", 1, "a.md", 12);
    family.give("two", &["a.md"]);
    assert_eq!(family.warnings("two"), ["a.md may also be changed by “Task with one”."]);
    family.edits("two", 1, "a.md", 14);
    assert_eq!(family.warnings("one"), ["a.md also edited by “Task with two”."]);
    family.close();
}

#[test]
fn deleting_a_thread_tells_who_is_no_longer_warned_about_it() {
    let family = Family::new("overlap-deleted");
    family.give("one", &[]);
    family.give("two", &[]);
    family.edits("one", 1, "a.md", 13);
    family.edits("two", 1, "a.md", 14);
    family.ends("two", 15);
    let told = family.store.delete_thread("two", 16).unwrap();
    let one = told
        .iter()
        .find(|(_, task)| task.child.as_ref().is_some_and(|child| child.thread == "one"))
        .unwrap();
    assert!(one.0 == "parent" && one.1.overlaps.is_empty());
    assert!(family.warnings("one").is_empty());
    family.close();
}

#[test]
fn a_folder_added_to_the_project_later_changes_no_earlier_turn() {
    let family = Family::new("overlap-added");
    family.give("one", &[]);
    family.give("two", &[]);
    family.edits("one", 1, "a.md", 13);
    for child in ["one", "two"] {
        family.ends(child, 20);
        family.compares(child, &["a.md"]);
    }
    let known = |family: &Family| {
        let files = serde_json::json!(family.store.task_files("one", 1).unwrap());
        (files, family.store.shared_counts("one", 1, 1).unwrap())
    };
    let before = known(&family);
    assert!(before.1.is_empty(), "{before:?}");
    family
        .store
        .conn
        .execute(
            "INSERT INTO project_folders(project,path,identity,main) VALUES ('p','/srv/more','more',0)",
            [],
        )
        .unwrap();
    assert_eq!(known(&family), before);
    family.close();
}

#[test]
fn what_the_parent_edited_before_the_handover_is_not_counted_against_the_child() {
    let family = Family::new("overlap-handover");
    family.store.create_turn("parent", "Go on", None, None, 6).unwrap();
    family.edits("parent", 2, "a.md", 11);
    family.give("one", &[]);
    family.edits("one", 1, "a.md", 13);
    family.ends("one", 14);
    family.compares("one", &["a.md"]);
    family
        .store
        .finish_turn("parent", 2, &TurnState::Done, None, 15)
        .unwrap();
    family.compares("parent", &["a.md"]);
    assert!(family.warnings("one").is_empty());
    assert!(family.store.shared_counts("one", 1, 1).unwrap().is_empty());
    family.close();
}

#[test]
fn each_child_is_told_its_own_files_and_what_nobody_accounts_for_and_never_anothers() {
    let children = ["one", "two", "three"];
    let own = |child: &str| format!("{child}.md");
    let edits = children.map(|child| (child, true));
    let compares = children.map(|child| (child, false));
    let in_turn = children.map(|child| [(child, false), (child, true)]);
    for steps in [[edits, compares].concat(), [compares, edits].concat(), in_turn.concat()] {
        let family = Family::new("changes-own");
        family.give("before", &[]);
        family.edits("before", 1, "early.md", 12);
        family.ends("before", 13);
        for child in children {
            family.give(child, &[]);
        }
        for (child, edits) in steps {
            if edits {
                family.edits(child, 1, &own(child), 13);
            } else {
                family.ends(child, 20);
                family.compares(child, &["one.md", "two.md", "three.md", "notes.md", "early.md"]);
            }
        }
        for child in children {
            let files = family.files(child);
            assert_eq!(files["reported"], serde_json::json!([own(child)]));
            assert_eq!(files["unattributed"], serde_json::json!(["early.md", "notes.md"]));
            let mut others: Vec<_> = children.into_iter().filter(|other| *other != child).collect();
            others.sort_unstable();
            let nobody = others.iter().map(|other| {
                format!("early.md and 1 other file changed while “Task with {other}” worked too. Lever can’t tell who changed them.")
            });
            assert_eq!(family.warnings(child), nobody.collect::<Vec<_>>());
            assert!(family.store.note_overlaps(child, 1).unwrap().is_empty());
        }
        family.close();
    }
}

#[test]
fn a_late_report_is_its_childs_own_and_accounts_for_the_file_only_where_the_folder_is_read_after_it() {
    for (two_ends, known) in [(14, false), (30, true)] {
        let family = Family::new("changes-later");
        family.give("one", &[]);
        family.give("two", &[]);
        family.store.finish_turn("one", 1, &TurnState::Done, None, 14).unwrap();
        family.compares("one", &["a.md"]);
        family.ends("two", two_ends);
        family.compares("two", &["a.md"]);
        assert_eq!((family.warnings("one").len(), family.warnings("two").len()), (1, 1));
        let harness = Some(TurnOrigin::Harness);
        assert_eq!(family.store.create_turn("one", "", None, harness, 16).unwrap(), 2);
        let mut told = family.edits("one", 2, "a.md", 17);
        told.sort();
        let both = [("one".to_owned(), 1), ("two".to_owned(), 1)];
        assert_eq!(told, both[..if known { 2 } else { 1 }], "{two_ends}");
        assert_eq!(family.store.tasks_beside("one", 2).unwrap(), both);
        for (child, known) in [("one", true), ("two", known)] {
            assert_eq!(family.warnings(child).is_empty(), known, "{child} {two_ends}");
            let expected = if known { vec![] } else { vec!["a.md"] };
            assert_eq!(
                family.files(child)["unattributed"],
                serde_json::json!(expected),
                "{child} {two_ends}"
            );
        }
        let (_, task) = family.store.task_for_child("one").unwrap().unwrap();
        assert_eq!(task.changes.unwrap().reported, ["a.md"]);
        assert!(family.edits("one", 2, "a.md", 18).is_empty());
        family.close();
    }
}

#[test]
fn what_the_parent_reported_stays_its_own_after_the_same_turn_reads_the_result() {
    let family = Family::new("changes-read");
    family.store.create_turn("parent", "Go on", None, None, 6).unwrap();
    family.give("one", &[]);
    family.edits("parent", 2, "a.md", 13);
    family.ends("one", 20);
    family.compares("one", &["a.md", "notes.md"]);
    let unattributed = || family.files("one")["unattributed"].clone();
    assert_eq!(unattributed(), serde_json::json!(["notes.md"]));
    let (_, task) = family.store.task_for_child("one").unwrap().unwrap();
    family.store.result_read("parent", &task.id, 2, true, 30).unwrap();
    assert_eq!(unattributed(), serde_json::json!(["notes.md"]));
    family
        .store
        .finish_turn("parent", 2, &TurnState::Done, None, 20)
        .unwrap();
    family.store.create_turn("parent", "Go on", None, None, 20).unwrap();
    family.edits("parent", 3, "notes.md", 20);
    assert_eq!(
        unattributed(),
        serde_json::json!(["notes.md"]),
        "it began after the child ended"
    );
    family.close();
}

#[test]
fn a_file_another_thread_edits_again_after_a_child_began_is_not_held_against_the_child() {
    let family = Family::new("changes-again");
    family.give("before", &[]);
    family.edits("before", 1, "early.md", 12);
    family.give("one", &[]);
    family.ends("one", 20);
    family.compares("one", &["early.md"]);
    let unattributed = || {
        let files = serde_json::json!(family.store.task_files("one", 1).unwrap());
        files["unattributed"].clone()
    };
    assert_eq!(unattributed(), serde_json::json!(["early.md"]));
    assert_eq!(family.store.tasks_beside("before", 1).unwrap().len(), 2);
    family.edits("before", 1, "early.md", 19);
    assert_eq!(unattributed(), serde_json::json!([]));
    family.close();
}

#[test]
fn another_threads_edit_accounts_for_a_file_only_when_made_while_the_child_worked() {
    for (editor, own_turns) in [("parent", false), ("two", false), ("two", true)] {
        for made in 0..16 {
            let [before, during, between, during_next] = [1, 2, 4, 8].map(|bit| made & bit != 0);
            for next in [None, Some("b.md"), Some("a.md")] {
                let skipped = if next.is_none() { during_next } else { before };
                if skipped {
                    continue;
                }
                let case = format!("{editor} {own_turns} {made} {next:?}");
                let family = Family::new("changes-when");
                family.store.create_turn("parent", "Go on", None, None, 6).unwrap();
                family.give("two", &[]);
                let edits = |made: bool, at| {
                    if !made {
                        return;
                    }
                    let (mut turn, ..) = family.store.latest_turn(editor).unwrap().unwrap();
                    if own_turns {
                        family
                            .store
                            .finish_turn(editor, turn, &TurnState::Done, None, at)
                            .unwrap();
                        let harness = Some(TurnOrigin::Harness);
                        turn = family.store.create_turn(editor, "", None, harness, at).unwrap();
                    }
                    family.edits(editor, turn, "a.md", at);
                    if own_turns {
                        family
                            .store
                            .finish_turn(editor, turn, &TurnState::Done, None, at)
                            .unwrap();
                    }
                };
                let told = || {
                    let (_, task) = family.store.task_for_child("quiet").unwrap().unwrap();
                    (family.files("quiet")["unattributed"].clone(), task.changes)
                };
                edits(before, 12);
                family.give("quiet", &[]);
                edits(during, 15);
                family.ends("quiet", 20);
                family.compares("quiet", &["a.md"]);
                let first = told();
                assert_eq!(first.0, serde_json::json!(if during { vec![] } else { vec!["a.md"] }));
                assert_eq!(first.1.is_none(), during, "{case}");
                edits(between, 50);
                assert_eq!(told(), first, "{case}");
                let mut unattributed = if during { vec![] } else { vec!["a.md"] };
                if let Some(file) = next {
                    let harness = Some(TurnOrigin::Harness);
                    let turn = family.store.create_turn("quiet", "", None, harness, 80).unwrap();
                    edits(during_next, 90);
                    family
                        .store
                        .finish_turn("quiet", turn, &TurnState::Done, None, 100)
                        .unwrap();
                    family.compares("quiet", &[file]);
                    if file == "b.md" || (during && !during_next) {
                        unattributed.push(file);
                    }
                }
                let last = told();
                assert_eq!(last.0, serde_json::json!(unattributed), "{case}");
                edits(true, 110);
                assert_eq!(told(), last, "{case}");
                family.ends("two", 120);
                family.compares("two", &["a.md"]);
                assert_eq!(told().0, last.0, "{case}");
                let warned = family.warnings("quiet");
                let doubted = unattributed.contains(&"a.md") && !own_turns;
                assert_eq!(warned.len(), usize::from(doubted), "{case} {warned:?}");
                family.close();
            }
        }
    }
}

#[test]
fn an_edit_made_before_the_folder_was_compared_accounts_for_the_file() {
    for reported_first in [true, false] {
        for (edited, accounted) in [(20, true), (21, true), (22, false)] {
            let family = Family::new("changes-compared");
            family.give("one", &[]);
            family.give("two", &[]);
            family.ends("one", 20);
            let steps = [reported_first, !reported_first];
            for reports in steps {
                if reports {
                    family.edits("two", 1, "a.md", edited);
                } else {
                    family.compares_at("one", &["a.md"], 21);
                }
            }
            family.ends("two", 30);
            family.compares("two", &["a.md"]);
            let expected = if accounted { vec![] } else { vec!["a.md"] };
            let case = format!("{reported_first} {edited}");
            assert_eq!(
                family.files("one")["unattributed"],
                serde_json::json!(expected),
                "{case}"
            );
            assert_eq!(family.warnings("one").is_empty(), accounted, "{case}");
            family.close();
        }
    }
}

#[test]
fn turns_a_harness_goes_on_with_belong_to_the_task_until_the_person_writes() {
    let family = Family::new("changes-harness");
    family.give("one", &[]);
    family.give("two", &[]);
    family.edits("one", 1, "a.md", 13);
    family.edits("two", 1, "a.md", 13);
    assert_eq!(family.warnings("one"), ["a.md also edited by “Task with two”."]);
    family.store.finish_turn("one", 1, &TurnState::Done, None, 14).unwrap();
    family.compares("one", &["a.md"]);
    let compared = || {
        let files = serde_json::json!(family.store.task_files("one", 1).unwrap());
        (files["reported"].clone(), files["comparison"].clone())
    };
    assert_eq!(compared(), (serde_json::json!(["a.md"]), "complete".into()));
    let begin = |origin, at| family.store.create_turn("one", "", None, origin, at).unwrap();
    assert_eq!(begin(Some(TurnOrigin::Harness), 15), 2);
    family.edits("two", 1, "b.md", 16);
    let mut told = family.edits("one", 2, "b.md", 17);
    told.sort();
    assert_eq!(told, [("one".to_owned(), 1), ("two".to_owned(), 1)]);
    for (child, other) in [("one", "two"), ("two", "one")] {
        let both = format!("a.md and 1 other file also edited by “Task with {other}”.");
        assert_eq!(family.warnings(child), [both]);
    }
    assert_eq!(compared(), (serde_json::json!(["a.md", "b.md"]), "partial".into()));
    family.store.finish_turn("one", 2, &TurnState::Done, None, 18).unwrap();
    assert_eq!(begin(None, 19), 3);
    assert!(family.edits("one", 3, "c.md", 20).is_empty());
    assert_eq!(begin(Some(TurnOrigin::Harness), 21), 4);
    family.edits("one", 4, "d.md", 22);
    assert_eq!(compared().0, serde_json::json!(["a.md", "b.md"]));
    family.close();
}

#[test]
fn a_file_is_new_to_a_turn_once_and_its_edit_is_newer_whenever_another_turn_began_since() {
    let family = Family::new("edits-again");
    family.give("one", &[]);
    let edited = |file: &str| {
        let saved = family.store.files_edited("one", 1, &[file.into()], 13).unwrap();
        (saved.new_file, saved.newer_edit)
    };
    assert_eq!(edited("a.md"), (true, true));
    assert_eq!(edited("a.md"), (false, false));
    family.store.create_turn("parent", "Go on", None, None, 14).unwrap();
    assert_eq!(edited("a.md"), (false, true));
    assert_eq!(edited("b.md"), (true, true));
    family.close();
}

#[test]
fn a_summary_names_changed_files_once_and_counts_the_ones_it_leaves_out() {
    let family = Family::new("changes-summary");
    family.give("one", &[]);
    family.give("two", &[]);
    let changes = |child: &str| family.store.task_for_child(child).unwrap().unwrap().1.changes;
    assert_eq!(changes("one"), None);
    let edited = |child: &str, file: &str| {
        let saved = family.store.files_edited(child, 1, &[file.into()], 13).unwrap();
        saved.newer_edit
    };
    assert!(edited("one", "shared.md") && !edited("one", "shared.md"));
    assert!(edited("two", "shared.md"));
    for file in 0..10 {
        assert!(edited("one", &format!("{file}.md")));
    }
    family.store.note_overlaps("one", 1).unwrap();
    family.ends("one", 20);
    family.ends("two", 20);
    family.compares("one", &["0.md", "shared.md", "Cargo.lock", "notes.md"]);
    family.compares("two", &["notes.md"]);
    let shown = changes("one").unwrap();
    assert_eq!((shown.reported.len(), shown.reported_count), (8, 10));
    assert_eq!(
        (shown.unattributed, shown.unattributed_count),
        (vec!["Cargo.lock".into()], 1)
    );
    assert_eq!(changes("two"), None, "its warnings name both files");
    let listed = family.store.task_history("parent", None).unwrap().tasks;
    assert_eq!(listed.iter().filter(|task| task.changes.is_some()).count(), 1);
    family
        .store
        .conn
        .execute("UPDATE tasks SET limited_to='commands'", [])
        .unwrap();
    assert_eq!(changes("one"), None);
    family.close();
}

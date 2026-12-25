use super::branches::{Tree, folder};
use super::limits::ordinary;
use super::*;
use crowbar_protocol::lever::TaskReport;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

const FILE: &str = "/tmp/shared.md";

impl Tree {
    fn edits(&self, thread: &str, path: &str) -> Vec<(String, u64)> {
        let turn = self.last_turn(thread);
        self.store.files_edited(thread, turn, &[path.into()], 13).unwrap();
        self.store.note_overlaps(thread, turn).unwrap()
    }

    fn give_files(&self, parent: &str, child: &str, files: &[&str]) -> String {
        let mut request = self.request(parent, 1, &TaskReport::Each);
        request.assignments[0].files = files.iter().map(|file| (*file).to_owned()).collect();
        let plan = ordinary(child, "full-access");
        let given = self
            .store
            .begin_group(&request, &folder(), &[plan], admission(false, 12));
        let id = given.unwrap().1.remove(0).id;
        self.store.note_overlaps(child, 1).unwrap();
        id
    }

    fn compares(&self, thread: &str, files: &[&str]) {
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
        let turn = self.last_turn(thread);
        self.store
            .conn
            .execute(
                "INSERT INTO turn_changes(turn_id,project,files,file_count,incomplete,base,compared_at)
                 SELECT id,'p',?3,?4,0,'/tmp',20 FROM turns WHERE thread_id=?1 AND turn_number=?2",
                params![
                    thread,
                    turn as i64,
                    serde_json::json!(files).to_string(),
                    files.len() as i64
                ],
            )
            .unwrap();
        self.store.note_overlaps(thread, turn).unwrap();
    }

    fn warnings(&self, task: &str) -> Vec<String> {
        let overlaps = self.summary(task).overlaps;
        overlaps
            .iter()
            .map(crowbar_protocol::lever::TaskOverlap::warning)
            .collect()
    }

    fn unattributed(&self, task: &str) -> serde_json::Value {
        let child = self.child(task);
        serde_json::json!(self.store.task_files(&child.thread, child.turn).unwrap())["unattributed"].clone()
    }

    fn side(&self, parent: &str, side: &str) {
        begin_thread(&self.store, side, side);
        self.store
            .conn
            .execute(
                "INSERT INTO thread_sides(child,parent,parent_turn,instance,model,effort,cwd,folder_id,access)
                 VALUES(?1,?2,1,'work','m','high','/tmp','folder','full-access')",
                [side, parent],
            )
            .unwrap();
    }
}

#[test]
fn a_thread_two_levels_away_is_warned_about_only_what_it_changes_after_the_work_began() {
    let tree = Tree::new("related-levels");
    let [one, two] = ["one", "two"].map(|child| tree.give_files("top", child, &[]));
    tree.edits("top", FILE);
    tree.edits("one", FILE);
    assert_eq!(tree.warnings(&one), ["shared.md also edited by the parent."]);
    let below = tree.give_files("one", "below", &[]);
    tree.edits("below", FILE);
    assert!(tree.warnings(&below).is_empty(), "{:?}", tree.warnings(&below));
    assert_eq!(tree.edits("top", FILE), [("below".to_owned(), 1)]);
    assert_eq!(tree.warnings(&below), ["shared.md also edited by “Top”."]);
    tree.edits("two", FILE);
    let beside_two: BTreeSet<_> = tree
        .summary(&two)
        .overlaps
        .into_iter()
        .map(|overlap| overlap.thread)
        .collect();
    assert_eq!(beside_two, ["below", "one", "top"].map(str::to_owned).into());
    assert_eq!(tree.warnings(&below).len(), 2, "{:?}", tree.warnings(&below));
    tree.close();
}

#[test]
fn a_change_a_delegate_far_below_reported_is_accounted_for_at_every_level() {
    let tree = Tree::new("related-explained");
    let [one, two] = ["one", "two"].map(|child| tree.give_files("top", child, &[]));
    let below = tree.give_files("one", "below", &[]);
    let last = tree.give_files("below", "last", &[]);
    tree.edits("last", FILE);
    for thread in ["last", "below", "one", "two", "top"] {
        tree.end_turn(thread, &TurnState::Done);
        tree.compares(thread, &["shared.md", "unknown.md"]);
    }
    for task in [&one, &two, &below] {
        assert_eq!(tree.unattributed(task), serde_json::json!(["unknown.md"]));
    }
    assert_eq!(tree.unattributed(&last), serde_json::json!(["unknown.md"]));
    let shared = tree.store.shared_counts("top", 1, 1).unwrap();
    assert_eq!(shared.get(&1), Some(&2), "both files may be another thread's");
    tree.close();
}

#[test]
fn files_given_on_are_no_overlap_until_the_thread_that_gave_them_changes_them_too() {
    let tree = Tree::new("related-given-on");
    let one = tree.give_files("top", "one", &["src"]);
    let below = tree.give_files("one", "below", &["src/a.rs"]);
    let last = tree.give_files("below", "last", &["src/a.rs"]);
    let warned = |tree: &Tree| [&one, &below, &last].map(|task| tree.warnings(task));
    let none = || [(); 3].map(|()| Vec::<String>::new());
    assert_eq!(warned(&tree), none());
    tree.edits("last", "/tmp/src/a.rs");
    assert_eq!(warned(&tree), none());
    tree.edits("last", "/tmp/src/b.rs");
    let [by_one, _, by_last] = warned(&tree);
    assert_eq!(by_one.len(), 1, "{by_one:?}");
    assert!(by_one[0].starts_with("src/b.rs may also be changed by"), "{by_one:?}");
    assert_eq!(by_last.len(), 1, "{by_last:?}");
    tree.edits("one", "/tmp/src/a.rs");
    let [_, by_below, by_last] = warned(&tree);
    assert_eq!(by_below, ["src/a.rs may also be changed by the parent."]);
    assert!(
        by_last
            .iter()
            .any(|warning| warning.starts_with("src/a.rs also edited by")),
        "{by_last:?}"
    );
    let beside = tree.give_files("top", "beside", &["src/a.rs"]);
    assert_eq!(tree.warnings(&beside).len(), 3, "{:?}", tree.warnings(&beside));
    tree.close();
}

#[test]
fn an_edit_by_anyone_the_child_gave_work_to_leaves_its_answer_without_a_folder_to_compare() {
    for (giver, path, counts) in [
        ("m", "/tmp/a.md", true),
        ("below", "/tmp/a.md", true),
        ("m", "/elsewhere/a.md", false),
    ] {
        let tree = Tree::new("related-evidence");
        let task = tree.give("top", &["m"]).remove(0);
        let edited = || tree.store.edited_its_folder_since("m", tree.child(&task).turn).unwrap();
        if giver == "below" {
            tree.give("m", &["below"]);
        }
        tree.give(giver, &["last"]);
        tree.edits("top", FILE);
        assert!(!edited());
        tree.edits("last", path);
        assert_eq!(edited(), counts, "{giver} {path}");
        for thread in ["last", "below"] {
            if tree.store.latest_turn(thread).unwrap().is_some() {
                tree.end(thread, &TurnState::Done);
            }
        }
        assert_eq!(edited(), counts, "{giver} {path} after it ended");
        tree.close();
    }

    let tree = Tree::new("related-evidence-again");
    tree.give("top", &["m"]);
    tree.give("m", &["below"]);
    tree.edits("below", FILE);
    for thread in ["below", "m"] {
        tree.end(thread, &TurnState::Done);
    }
    let turn = tree.follow_up("m");
    assert!(tree.store.edited_its_folder_since("m", 1).unwrap());
    assert!(!tree.store.edited_its_folder_since("m", turn).unwrap());
    tree.close();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Works,
    Reads,
    Side,
}

struct Member {
    parent: Option<usize>,
    kind: Kind,
}

fn line(members: &[Member], from: usize) -> Vec<usize> {
    let mut line = vec![from];
    while let Member {
        parent: Some(parent),
        kind: Kind::Works | Kind::Side,
    } = members[line[line.len() - 1]]
    {
        line.push(parent);
    }
    line
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn everyone_in_a_branch_is_beside_everyone_else_and_only_a_thread_above_changed_it_first(
        wanted in prop::collection::vec((any::<prop::sample::Index>(), 0..5u8), 1..10),
    ) {
        let mut tree = Tree::new("related-random");
        tree.limits.set(BranchLimits { levels: 16, active: 99 });
        let mut members = vec![Member { parent: None, kind: Kind::Works }];
        let name = |at: usize| if at == 0 { "top".to_owned() } else { format!("t{at}") };
        let mut tasks = BTreeMap::new();
        tree.edits("top", FILE);
        for (at, kind) in wanted {
            let parent = at.index(members.len());
            let kind = match kind {
                _ if members[parent].kind == Kind::Reads => Kind::Reads,
                0..=2 => Kind::Works,
                3 => Kind::Side,
                _ => Kind::Reads,
            };
            let child = name(members.len());
            tree.limited = kind == Kind::Reads;
            if kind == Kind::Side {
                tree.side(&name(parent), &child);
            } else if let Ok(given) = tree.try_give(&name(parent), &[&child], &TaskReport::Each) {
                if kind == Kind::Works {
                    tasks.insert(members.len(), given[0].clone());
                }
            } else {
                continue;
            }
            members.push(Member { parent: Some(parent), kind });
            if kind != Kind::Reads {
                tree.edits(&child, FILE);
            }
        }
        let lines: Vec<_> = (0..members.len()).map(|at| line(&members, at)).collect();
        let together = |one: usize, other: usize| lines[one].last() == lines[other].last();
        for (&at, task) in &tasks {
            let beside: BTreeSet<_> = tree.store.tasks_beside(&name(at), 1).unwrap().into_iter().map(|(thread, _)| thread).collect();
            let expected: BTreeSet<_> = tasks.keys().filter(|&&other| together(at, other)).map(|&other| name(other)).collect();
            prop_assert_eq!(beside, expected);
            let warned: BTreeSet<_> = tree.summary(task).overlaps.into_iter().map(|overlap| overlap.thread).collect();
            let expected: BTreeSet<_> = (0..members.len())
                .filter(|&other| together(at, other) && !lines[at].contains(&other) && !lines[other].contains(&at))
                .map(name)
                .collect();
            prop_assert_eq!(warned, expected);
        }
        tree.close();
    }
}

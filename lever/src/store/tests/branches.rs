use super::limits::{limited, ordinary, task};
use super::*;
use crate::store::{CheckedFolder, DelegateGroup, DelegatePlan, GroupStop};
use crowbar_protocol::lever::{
    DelegateAccess, DelegationSettings, MAX_ACTIVE_DELEGATES, RecoverTasks, RecoveryAction, TaskChild, TaskReport,
    TaskState, TaskSummary,
};
use proptest::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) struct Tree {
    pub(super) store: Store,
    given: Cell<usize>,
    pub(super) limits: Cell<BranchLimits>,
    pub(super) limited: bool,
    waiting: RefCell<HashMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    child: String,
    turn: i64,
    group: String,
    state: String,
    stopped: Option<String>,
    delivery: String,
    within: Option<String>,
    parent: String,
    given_in: i64,
}

impl Row {
    fn open(&self) -> bool {
        matches!(self.state.as_str(), "starting" | "working")
    }

    fn began(&self) -> bool {
        self.turn > 0
    }
}

pub(super) fn folder() -> CheckedFolder {
    CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    }
}

impl Tree {
    pub(super) fn new(name: &str) -> Self {
        let store = store_in_temp(name);
        begin_thread(&store, "top", "Top");
        let tree = Self {
            store,
            given: Cell::new(0),
            limits: Cell::new(BranchLimits::default()),
            limited: false,
            waiting: RefCell::default(),
        };
        tree.quickly();
        tree
    }

    fn quickly(&self) {
        self.store
            .conn
            .execute_batch("PRAGMA locking_mode=EXCLUSIVE; PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;")
            .unwrap();
    }

    pub(super) fn request(&self, parent: &str, children: usize, report: &TaskReport) -> DelegateGroup {
        self.given.set(self.given.get() + 1);
        let mut request = task();
        request.thread = parent.into();
        request.turn = self.last_turn(parent);
        request.key = format!("key-{}", self.given.get());
        request.report = report.clone();
        let choice = request.assignments.pop().unwrap();
        request.assignments = vec![choice; children];
        request
    }

    fn plan(&self, child: &str, access: Option<DelegateAccess>) -> DelegatePlan {
        if let Some(access) = access {
            limited(child, access)
        } else {
            ordinary(child, "full-access")
        }
    }

    pub(super) fn try_give(&self, parent: &str, children: &[&str], report: &TaskReport) -> Result<Vec<String>, String> {
        self.try_give_in_order(parent, children, &vec![&[][..]; children.len()], report)
    }

    pub(super) fn try_give_in_order(
        &self,
        parent: &str,
        children: &[&str],
        orders: &[&[u32]],
        report: &TaskReport,
    ) -> Result<Vec<String>, String> {
        let mut request = self.request(parent, children.len(), report);
        let mut plans = Vec::new();
        for ((choice, child), after) in request.assignments.iter_mut().zip(children).zip(orders) {
            choice.after = after.to_vec();
            choice.purpose = Some((*child).to_owned());
            let plan = self.plan(child, self.limited.then_some(DelegateAccess::Commands));
            plans.push(if after.is_empty() {
                plan
            } else {
                DelegatePlan::Waits {
                    access: plan.access(),
                    mode: plan.mode(),
                    tools: plan.tools(),
                    allowed: true,
                    why: None,
                    copy: None,
                }
            });
        }
        let admission = Admission {
            limits: self.limits.get(),
            ..admission(false, 12)
        };
        let (_, tasks) = self.store.begin_group(&request, &folder(), &plans, admission)?;
        for (task, child) in tasks.iter().zip(children).filter(|(task, _)| task.waits_to_start()) {
            self.waiting.borrow_mut().insert(task.id.clone(), (*child).to_owned());
        }
        Ok(tasks.into_iter().map(|task| task.id).collect())
    }

    pub(super) fn start(&self) -> Vec<String> {
        let due = self.store.due_tasks().unwrap();
        due.into_iter()
            .map(|waiting| {
                let id = waiting.task.id;
                let access = waiting.task.access;
                let access = (access != DelegateAccess::Parent).then_some(access);
                let plan = self.plan(&self.waiting.borrow()[&id], access);
                self.store
                    .begin_waiting(&id, &plan, 21, PROJECT_LIMIT)
                    .unwrap()
                    .unwrap();
                id
            })
            .collect()
    }

    pub(super) fn give(&self, parent: &str, children: &[&str]) -> Vec<String> {
        self.try_give(parent, children, &TaskReport::Each).unwrap()
    }

    pub(super) fn last_turn(&self, thread: &str) -> u64 {
        self.store.latest_turn(thread).unwrap().unwrap().0
    }

    pub(super) fn works(&self, thread: &str) -> bool {
        self.store.latest_turn(thread).unwrap().unwrap().1 == TurnState::Working
    }

    pub(super) fn end_turn(&self, thread: &str, state: &TurnState) {
        let turn = self.last_turn(thread);
        self.store.finish_turn(thread, turn, state, None, 20).unwrap();
    }

    pub(super) fn settle(&self) {
        loop {
            let ended = self.store.tasks_to_finish().unwrap();
            if ended.is_empty() && self.store.end_held_out(21).unwrap().is_empty() {
                return;
            }
            for (thread, turn) in ended {
                assert!(self.store.finish_task(&thread, turn, 21).unwrap().finished().is_some());
            }
        }
    }

    pub(super) fn end(&self, thread: &str, state: &TurnState) {
        self.end_turn(thread, state);
        self.settle();
    }

    pub(super) fn deliver(&self, parent: &str) -> Option<(u64, Vec<String>)> {
        if self.works(parent) {
            return None;
        }
        let ready: Vec<(String, String)> = self
            .store
            .conn
            .prepare(
                "SELECT g.id,t.id FROM task_groups g JOIN tasks t ON t.group_id=g.id JOIN task_arrivals a ON a.task=t.id
                 WHERE g.parent_thread=?1 AND a.arrival='next' ORDER BY g.seq,t.position",
            )
            .unwrap()
            .query_map([parent], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let group = ready.first()?.0.clone();
        let tasks: Vec<_> = ready
            .into_iter()
            .filter(|(of, _)| *of == group)
            .map(|(_, id)| id)
            .collect();
        let target = crate::store::TaskReturn {
            tasks: tasks.clone(),
            recovered: false,
            parent: parent.into(),
            turn: 1,
            group,
            cwd: "/tmp".into(),
            instance: self.store.thread_meta(parent).unwrap().unwrap().harness_instance,
        };
        let inputs: Vec<_> = self
            .store
            .group_results(&target, &[])
            .unwrap()
            .into_iter()
            .filter_map(|result| result.note_input)
            .collect();
        let (turn, _) = self.store.begin_result_turn(&target, "Results", 23, &inputs).unwrap();
        Some((turn, tasks))
    }

    pub(super) fn state(&self, task: &str) -> String {
        self.text("SELECT state FROM tasks WHERE id=?1", task)
    }

    pub(super) fn text(&self, query: &str, id: &str) -> String {
        self.store.conn.query_row(query, [id], |row| row.get(0)).unwrap()
    }

    pub(super) fn group_of(&self, task: &str) -> String {
        self.text("SELECT group_id FROM tasks WHERE id=?1", task)
    }

    pub(super) fn delivery(&self, task: &str) -> String {
        self.text(
            "SELECT delivery FROM task_groups g JOIN tasks t ON t.group_id=g.id WHERE t.id=?1",
            task,
        )
    }

    pub(super) fn arrival(&self, task: &str) -> String {
        self.text("SELECT arrival FROM task_arrivals WHERE task=?1", task)
    }

    pub(super) fn child(&self, task: &str) -> TaskChild {
        self.store
            .conn
            .query_row("SELECT child_thread,child_turn FROM tasks WHERE id=?1", [task], |row| {
                Ok(TaskChild {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                })
            })
            .unwrap()
    }

    pub(super) fn summary(&self, task: &str) -> TaskSummary {
        let giver = "SELECT g.parent_thread FROM task_groups g JOIN tasks t ON t.group_id=g.id WHERE t.id=?1";
        let tasks = self
            .store
            .group_tasks(&self.text(giver, task), &self.group_of(task))
            .unwrap();
        tasks.into_iter().find(|one| one.id == task).unwrap()
    }

    pub(super) fn reopen(&mut self) {
        let path = self.store.path().to_owned();
        self.store
            .conn
            .execute_batch("PRAGMA locking_mode=NORMAL; UPDATE meta SET value=value;")
            .unwrap();
        self.store = Store::open(&path, 30).unwrap();
        self.quickly();
    }

    pub(super) fn close(self) {
        let path = self.store.path().to_owned();
        self.store.close().unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    pub(super) fn rows(&self) -> BTreeMap<String, Row> {
        self.store
            .conn
            .prepare(
                "SELECT t.id,COALESCE(t.child_thread,t.id),COALESCE(t.child_turn,0),t.group_id,t.state,t.stop_scope,g.delivery,g.within_task,
                        g.parent_thread,g.parent_turn FROM tasks t JOIN task_groups g ON g.id=t.group_id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    Row {
                        child: row.get(1)?,
                        turn: row.get(2)?,
                        group: row.get(3)?,
                        state: row.get(4)?,
                        stopped: row.get(5)?,
                        delivery: row.get(6)?,
                        within: row.get(7)?,
                        parent: row.get(8)?,
                        given_in: row.get(9)?,
                    },
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn names(&self, query: &str) -> BTreeSet<String> {
        self.store
            .conn
            .prepare(query)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn threads(&self) -> Vec<String> {
        let children = self.rows().into_values().filter(Row::began).map(|row| row.child);
        let threads: BTreeSet<_> = std::iter::once("top".to_owned()).chain(children).collect();
        threads.into_iter().collect()
    }

    fn independent(&self) -> BTreeSet<String> {
        self.names("SELECT child_thread FROM promotions")
    }

    fn at_work(&self) -> BTreeSet<String> {
        self.names(
            "SELECT thread_id FROM turns WHERE state='working' UNION SELECT thread_id FROM queued WHERE state='queued'
             UNION SELECT COALESCE(child_thread,id) FROM tasks WHERE state IN ('starting','working')",
        )
    }

    fn parents(&self) -> HashMap<String, String> {
        let independent = self.independent();
        self.rows()
            .into_values()
            .filter(|row| !independent.contains(&row.child))
            .map(|row| (row.child, row.parent))
            .collect()
    }

    pub(super) fn offered(&self, giver: &str, task: &str, action: &RecoveryAction) -> Option<RecoverTasks> {
        let tasks = self.store.group_tasks(giver, &self.group_of(task)).unwrap();
        action.request(giver, &tasks)
    }

    pub(super) fn keep_sessions(&self) {
        self.store
            .conn
            .execute(
                "UPDATE threads SET session_instance=harness_instance,harness_session_id=id",
                [],
            )
            .unwrap();
    }

    pub(super) fn follow_up(&self, thread: &str) -> u64 {
        self.store.begin_turn(thread, None, "Go on", None, 22).unwrap()
    }
}

fn above(parents: &HashMap<String, String>, thread: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current = thread;
    while let Some(parent) = parents.get(current) {
        assert!(!found.contains(parent) && parent != thread, "{thread} is above itself");
        found.push(parent.clone());
        current = parent;
    }
    found
}

fn given_under(rows: &BTreeMap<String, Row>, independent: &BTreeSet<String>, task: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut pending = vec![task.to_owned()];
    while let Some(giver) = pending.pop() {
        for (id, row) in rows {
            if row.within.as_ref() == Some(&giver) && !independent.contains(&row.child) && found.insert(id.clone()) {
                pending.push(id.clone());
            }
        }
    }
    found
}

#[test]
fn a_thread_has_room_exactly_when_its_level_and_both_counts_allow_it() {
    use crate::store::{Full, PlacesTaken};
    for levels in DelegationSettings::LEVELS {
        for active in DelegationSettings::ACTIVE {
            let limits = BranchLimits {
                levels,
                active: active.into(),
            };
            for level in 0..=6 {
                for parent in 0..=5 {
                    for branch in 0..=20 {
                        let taken = PlacesTaken { parent, branch, level };
                        let fits = |count: usize| {
                            level < levels && parent + count <= MAX_ACTIVE_DELEGATES && branch + count <= limits.active
                        };
                        match limits.room(taken) {
                            Ok(room) => assert!(room > 0 && fits(room) && !fits(room + 1), "{limits:?} {taken:?}"),
                            Err(full) => {
                                assert!(!fits(1), "{limits:?} {taken:?}");
                                assert_eq!(full == Full::LastLevel, level >= levels, "{limits:?} {taken:?}");
                                if full == Full::Branch {
                                    assert!(parent < MAX_ACTIVE_DELEGATES && branch >= limits.active);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let far = PlacesTaken {
        parent: usize::MAX,
        branch: usize::MAX,
        level: u8::MAX,
    };
    assert_eq!(BranchLimits::default().places(far), Err(Full::Parent));
}

#[test]
fn the_last_level_a_setting_allows_takes_work_and_gives_none() {
    for levels in DelegationSettings::LEVELS {
        let tree = Tree::new("branch-levels");
        tree.limits.set(BranchLimits { levels, active: 16 });
        let mut giver = "top".to_owned();
        for level in 1..=levels {
            let child = format!("level-{level}");
            tree.give(&giver, &[&child]);
            let lineage = tree.store.lineage(&child).unwrap();
            assert_eq!((lineage.origin.as_str(), lineage.level), ("top", level));
            giver = child;
        }
        assert!(tree.try_give(&giver, &["too-deep"], &TaskReport::Each).is_err());
        assert!(tree.store.thread_meta("too-deep").unwrap().is_none());
        let tasks = tree.rows();
        let (last, _) = tasks.iter().find(|(_, row)| row.child == giver).unwrap();
        assert!(!tree.store.promote(&giver, last).unwrap().is_empty());
        assert_eq!(tree.store.lineage(&giver).unwrap().level, 0);
        tree.give(&giver, &["under-its-own"]);
        assert_eq!(tree.store.lineage("under-its-own").unwrap().origin, giver);
        tree.close();
    }
}

#[test]
fn delegates_of_every_level_share_the_places_of_the_thread_at_the_top() {
    for active in DelegationSettings::ACTIVE {
        let tree = Tree::new("branch-places");
        tree.limits.set(BranchLimits {
            levels: 3,
            active: active.into(),
        });
        let mut givers = std::collections::VecDeque::from(["top".to_owned()]);
        let mut given = 0;
        while given < usize::from(active) {
            let giver = givers.pop_front().unwrap();
            for _ in 0..MAX_ACTIVE_DELEGATES.min(usize::from(active) - given) {
                given += 1;
                let child = format!("child-{given}");
                tree.give(&giver, &[&child]);
                givers.push_back(child);
            }
        }
        assert_eq!(tree.store.active_in_branch("top").unwrap().len(), usize::from(active));
        for giver in &givers {
            assert!(
                tree.try_give(giver, &["one-too-many"], &TaskReport::Each).is_err(),
                "{active}"
            );
        }
        let last = format!("child-{given}");
        tree.end(&last, &TurnState::Done);
        let free = givers.iter().find(|giver| **giver != last).unwrap_or(&last);
        if *free != last {
            assert!(tree.try_give(free, &["a", "b"], &TaskReport::Each).is_err(), "{active}");
            tree.give(free, &["the-last-place"]);
        }
        tree.close();
    }
}

#[test]
fn a_lowered_limit_stops_nothing_and_holds_back_new_work_until_the_counts_fit() {
    let tree = Tree::new("branch-lowered");
    tree.give("top", &["a", "b"]);
    tree.give("a", &["c", "d"]);
    tree.limits.set(BranchLimits { levels: 1, active: 3 });
    assert!(tree.try_give("top", &["e"], &TaskReport::Each).is_err());
    assert!(tree.rows().values().all(Row::open));
    tree.end("c", &TurnState::Done);
    assert!(tree.try_give("top", &["e"], &TaskReport::Each).is_err());
    tree.end("d", &TurnState::Done);
    tree.end("b", &TurnState::Done);
    tree.give("top", &["e"]);
    assert!(tree.try_give("a", &["f"], &TaskReport::Each).is_err());
    tree.close();
}

#[test]
fn a_child_counts_once_whatever_keeps_it_at_work() {
    let tree = Tree::new("branch-once");
    let tasks = tree.give("top", &["a"]);
    let active = |tree: &Tree| tree.store.active_in_branch("top").unwrap().len();
    assert_eq!(active(&tree), 1);
    tree.end("a", &TurnState::Done);
    assert_eq!(active(&tree), 0);
    tree.follow_up("a");
    assert_eq!(active(&tree), 1);
    tree.give("a", &["b"]);
    tree.end("a", &TurnState::Done);
    assert_eq!(active(&tree), 1, "a follow-up's work holds its own place only");
    assert_eq!(tree.state(&tasks[0]), "done");
    assert!(!tree.store.promote("a", &tasks[0]).unwrap().is_empty());
    assert_eq!((active(&tree), tree.store.active_in_branch("a").unwrap().len()), (0, 1));
    tree.close();
}

#[test]
fn a_task_that_was_stopped_gives_no_more_work() {
    let tree = Tree::new("branch-stopped");
    let tasks = tree.give("top", &["a"]);
    tree.store.cancel_task(&tree.child(&tasks[0])).unwrap();
    assert!(tree.try_give("a", &["b"], &TaskReport::Each).is_err());
    assert!(tree.store.thread_meta("b").unwrap().is_none());
    tree.close();
}

#[test]
fn work_belongs_to_the_open_task_of_the_turn_that_gave_it() {
    let tree = Tree::new("branch-within");
    let own = tree.give("top", &["a"]).remove(0);
    let within = |task: &str| tree.rows()[task].within.clone();
    let first = tree.give("a", &["b"]).remove(0);
    assert_eq!(within(&first), Some(own.clone()));
    assert_eq!(within(&own), None);
    tree.end("a", &TurnState::Done);
    tree.store.begin_harness_turn("a", "", 22).unwrap();
    let beside = tree.give("a", &["c"]).remove(0);
    assert_eq!(within(&beside), Some(own.clone()), "the harness went on with the task");
    tree.end("a", &TurnState::Done);
    tree.follow_up("a");
    let asked = tree.give("a", &["d"]).remove(0);
    assert_eq!(within(&asked), None, "the person asked for this");
    tree.close();
}

fn all_scopes(tree: &Tree) -> BTreeMap<String, (Option<String>, String)> {
    let rows = tree.rows().into_iter();
    rows.map(|(id, row)| (id, (row.stopped, row.delivery))).collect()
}

fn nested() -> (Tree, [String; 6]) {
    let tree = Tree::new("branch-nested");
    tree.limits.set(BranchLimits { levels: 5, active: 16 });
    let [a, b] = <[String; 2]>::try_from(tree.give("top", &["a", "b"])).unwrap();
    let c = tree.give("a", &["c"]).remove(0);
    let d = tree.give("c", &["d"]).remove(0);
    let e = tree.give("b", &["e"]).remove(0);
    tree.end("a", &TurnState::Done);
    tree.follow_up("a");
    let f = tree.give("a", &["f"]).remove(0);
    (tree, [a, b, c, d, e, f])
}

#[test]
fn cancelling_a_task_stops_what_was_given_under_it_and_nothing_beside_it() {
    let (tree, [a, b, c, d, e, f]) = nested();
    let before = all_scopes(&tree);
    let below = tree.store.work_below(std::slice::from_ref(&a)).unwrap();
    let threads: Vec<_> = below
        .iter()
        .map(|task| task.child.as_ref().unwrap().thread.as_str())
        .collect();
    assert_eq!(threads, ["c", "d"]);
    tree.store.cancel_task(&tree.child(&a)).unwrap();
    let after = all_scopes(&tree);
    let task = Some("task".to_owned());
    assert_eq!(after[&a], (task.clone(), before[&a].1.clone()));
    for id in [&c, &d] {
        assert_eq!(after[id], (task.clone(), "suppressed".into()));
    }
    for id in [&b, &e, &f] {
        assert_eq!(after[id], before[id]);
    }
    tree.settle();
    assert_eq!(tree.state(&a), "stopped");
    tree.close();
}

#[test]
fn stopping_a_group_reaches_every_level_and_the_persons_stop_reaches_follow_ups_too() {
    for by_person in [false, true] {
        let (tree, [a, b, c, d, e, f]) = nested();
        let stop = |stop: &GroupStop| {
            let children: BTreeSet<_> = stop.children.iter().map(|child| child.thread.clone()).collect();
            let attached: BTreeSet<_> = stop.attached.iter().cloned().collect();
            (children, attached)
        };
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>();
        let planned = tree
            .store
            .group_to_stop("top", &tree.group_of(&a), by_person)
            .unwrap()
            .unwrap();
        let expected = if by_person {
            (names(&["a", "b"]), names(&["c", "d", "e", "f"]))
        } else {
            (names(&["a", "b", "c", "d", "e"]), names(&[]))
        };
        assert_eq!(stop(&planned), expected);
        tree.store.stop_group(&planned, 23).unwrap();
        let after = all_scopes(&tree);
        for id in [&a, &b, &c, &d, &e] {
            assert_eq!(after[id], (Some("task".into()), "suppressed".into()), "{by_person}");
        }
        assert_eq!(after[&f].0.is_some(), by_person);
        assert_eq!(after[&f].1, if by_person { "suppressed" } else { "collecting" });
        tree.close();
    }
}

#[test]
fn the_persons_stop_of_a_group_reaches_follow_ups_below_a_member_that_already_ended() {
    let tree = Tree::new("branch-below-ended");
    tree.limits.set(BranchLimits { levels: 5, active: 16 });
    let ended = tree.give("top", &["a", "b"]).remove(0);
    let [c, y] = [("a", "c"), ("c", "y")].map(|(giver, child)| tree.give(giver, &[child]).remove(0));
    tree.end("c", &TurnState::Done);
    tree.follow_up("c");
    let x = tree.give("c", &["x"]).remove(0);
    tree.end("c", &TurnState::Done);
    tree.end("a", &TurnState::Interrupted);
    assert_eq!(tree.state(&ended), "interrupted");
    let stop = tree
        .store
        .group_to_stop("top", &tree.group_of(&ended), true)
        .unwrap()
        .unwrap();
    let mut under_c = tree.store.attached_children("c", None).unwrap();
    under_c.push("c".into());
    assert_eq!(
        stop.attached.iter().collect::<BTreeSet<_>>(),
        under_c.iter().collect::<BTreeSet<_>>()
    );
    tree.store.stop_group(&stop, 23).unwrap();
    let after = all_scopes(&tree);
    for id in [&c, &y, &x] {
        assert_eq!(after[id], (Some("task".into()), "suppressed".into()));
    }
    tree.close();
}

#[test]
fn a_stop_that_cannot_be_saved_changes_no_level() {
    let (tree, [a, ..]) = nested();
    let stop = tree
        .store
        .group_to_stop("top", &tree.group_of(&a), true)
        .unwrap()
        .unwrap();
    let before = tree.rows();
    tree.store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF delivery ON main.task_groups WHEN NEW.within_task IS NOT NULL
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert!(tree.store.cancel_task(&tree.child(&a)).is_err());
    assert_eq!(tree.rows(), before);
    assert!(tree.store.stop_group(&stop, 23).is_err());
    assert_eq!(tree.rows(), before);
    assert!(tree.store.stop_tasks(Some("a"), None, None).is_err());
    assert_eq!(tree.rows(), before);
    tree.store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    tree.store.stop_group(&stop, 23).unwrap();
    assert!(tree.rows().values().all(|row| row.stopped.is_some()));
    tree.close();
}

#[test]
fn retrying_a_group_stop_drops_only_a_still_attached_replys_queue() {
    use crowbar_protocol::lever::QueuedState;

    let results = ["attached", "stopped", "delivered", "independent"].map(|scope| {
        let tree = Tree::new("retry-nested-stop");
        tree.limits.set(BranchLimits { levels: 4, active: 4 });
        let middle = tree.give("top", &["middle"]).remove(0);
        let child = tree.give("middle", &["child"]).remove(0);
        tree.end("child", &TurnState::Done);
        tree.end("middle", &TurnState::Interrupted);
        let turn = tree.follow_up("child");
        let store = &tree.store;
        store.bind_input_turn("child", turn, 1).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO queued(id,thread_id,turn_number,text,state,from_person,created_at)
             VALUES ('next','child',2,'Read the next chapter','queued',1,22);
             CREATE TEMP TRIGGER refuse BEFORE UPDATE OF delivery ON main.task_groups
             WHEN OLD.parent_thread='top' BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
        let group = tree.group_of(&middle);
        let stop = store.group_to_stop("top", &group, true).unwrap().unwrap();
        assert!(stop.whole_threads().any(|thread| thread == "child"));
        assert!(stop.input_owners.contains(&(child, "child".into())));
        assert!(store.stop_group(&stop, 23).is_err());
        assert!(store.take_stopped_group_inputs().unwrap().queues.is_empty());
        store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
        tree.end_turn("child", &TurnState::Stopped);
        match scope {
            "stopped" => store
                .conn
                .execute_batch("UPDATE task_groups SET stopped=1,delivery='suppressed' WHERE parent_thread='top'")
                .unwrap(),
            "delivered" => store
                .conn
                .execute_batch("UPDATE task_groups SET delivery='delivered',return_turn=1 WHERE parent_thread='top'")
                .unwrap(),
            "independent" => assert!(!store.promote("middle", &middle).unwrap().is_empty()),
            _ => {}
        }
        store.stop_group(&stop, 24).unwrap();
        let staged = store.take_stopped_group_inputs().unwrap().queues.contains_key("child");
        let dropped = store.drop_stopped_group_queue("child").unwrap();
        assert_eq!(dropped.len(), usize::from(staged));
        let state = store.queued_of("child", true).unwrap().pop().unwrap().1.state;
        tree.close();
        (scope, state)
    });
    assert_eq!(
        results,
        [
            ("attached", QueuedState::Dropped),
            ("stopped", QueuedState::Queued),
            ("delivered", QueuedState::Queued),
            ("independent", QueuedState::Queued),
        ]
    );
}

#[test]
fn a_stop_that_names_a_turn_reaches_all_work_of_the_task_that_turn_ends() {
    for (named, reaches) in [(1, true), (2, true), (0, false)] {
        let (tree, [a, _, c, d, _, f]) = nested();
        tree.end("a", &TurnState::Done);
        let named = if named == 0 { None } else { Some(named) };
        let Some(turn) = named else {
            let attached = tree.store.attached_children("a", None).unwrap();
            assert_eq!(attached.len(), 3, "{reaches}");
            tree.close();
            continue;
        };
        let attached: BTreeSet<_> = tree
            .store
            .attached_children("a", Some(turn))
            .unwrap()
            .into_iter()
            .collect();
        assert!(attached.contains("c") && attached.contains("d"), "{turn}");
        assert_eq!(attached.contains("f"), turn == 2);
        tree.store.stop_tasks(Some("a"), Some(turn), Some(turn)).unwrap();
        tree.settle();
        let after = all_scopes(&tree);
        for id in [&c, &d] {
            assert_eq!(after[id], (Some("thread".into()), "suppressed".into()), "{turn}");
        }
        assert_eq!(after[&f].0.is_some(), turn == 2);
        assert_eq!(tree.state(&a), "stopped");
        tree.close();
    }
}

#[test]
fn a_changed_parent_has_every_attached_level_below_it_checked_again() {
    let (tree, [_, _, c, ..]) = nested();
    let checked = || -> BTreeSet<_> {
        let links = tree.store.take_delegates_to_keep().unwrap();
        links.into_iter().map(|link| link.side).collect()
    };
    checked();
    tree.store.set_thread_mode("top", "ask-first", 24).unwrap();
    assert_eq!(checked().len(), 6);
    tree.store.set_thread_mode("c", "ask-first", 24).unwrap();
    assert_eq!(checked().into_iter().collect::<Vec<_>>(), ["c", "d"]);
    assert!(!tree.store.promote("c", &c).unwrap().is_empty());
    tree.store.set_thread_mode("top", "plan", 24).unwrap();
    let below = checked();
    assert!(!below.contains("c") && !below.contains("d") && below.contains("f"));
    tree.close();
}

#[test]
fn a_new_restricted_session_gets_the_tools_when_its_harness_carries_them_and_a_level_is_left() {
    for levels in 1..=4 {
        let tree = Tree::new("branch-tools");
        tree.limits.set(BranchLimits { levels, active: 16 });
        let mut giver = "top".to_owned();
        for level in 1..=levels {
            let kinds = ["ordinary", "without", "with"];
            let request = tree.request(&giver, kinds.len(), &TaskReport::Each);
            let children = kinds.map(|kind| format!("{kind}-{level}"));
            let plans = [0, 1, 2].map(|at| match limited(&children[at], DelegateAccess::Commands) {
                _ if at == 0 => ordinary(&children[at], "full-access"),
                DelegatePlan::Limited {
                    child,
                    name,
                    access,
                    continuation_key,
                    session_id,
                    why,
                    ..
                } => DelegatePlan::Limited {
                    child,
                    name,
                    access,
                    continuation_key,
                    session_id,
                    why,
                    tools: crate::store::DelegateTools::for_harness(at == 2),
                },
                plan => plan,
            });
            let admission = Admission {
                limits: tree.limits.get(),
                ..admission(false, 12)
            };
            tree.store.begin_group(&request, &folder(), &plans, admission).unwrap();
            for (at, child) in children.iter().enumerate() {
                let session = tree.store.limited_session(child, "work").unwrap();
                let expected = (at > 0).then_some(at == 2 && level < levels);
                assert_eq!(
                    session.map(|session| session.delegates),
                    expected,
                    "{child} of {levels}"
                );
                if at != 2 {
                    tree.end(child, &TurnState::Done);
                }
            }
            giver = children[2].clone();
        }
        tree.close();
    }
}

#[test]
fn whether_a_restricted_session_can_delegate_stays_with_the_child() {
    let mut tree = Tree::new("branch-can-delegate");
    tree.limited = true;
    let first = tree.give("top", &["a"]).remove(0);
    let can = |tree: &Tree, table: &str| {
        let query = format!("SELECT can_delegate FROM {table} WHERE child_thread='a' ORDER BY rowid DESC LIMIT 1");
        tree.store
            .conn
            .query_row(&query, [], |row| row.get::<_, bool>(0))
            .unwrap()
    };
    assert!(!can(&tree, "tasks"));
    tree.store.conn.execute("UPDATE tasks SET can_delegate=1", []).unwrap();
    tree.end("a", &TurnState::Done);
    tree.store
        .conn
        .execute(
            "UPDATE threads SET harness_session_id='saved',session_instance=harness_instance WHERE id='a'",
            [],
        )
        .unwrap();
    let mut request = tree.request("top", 1, &TaskReport::Each);
    request.assignments[0].continue_child = Some("a".into());
    let plan = crate::store::DelegatePlan::Limited {
        tools: crate::store::DelegateTools::None,
        why: None,
        access: DelegateAccess::Commands,
        child: "a".into(),
        name: "Example".into(),
        continuation_key: Some("store".into()),
        session_id: Some("saved".into()),
    };
    let (_, tasks) = tree
        .store
        .begin_group(&request, &folder(), &[plan], admission(false, 25))
        .unwrap();
    assert_ne!(tasks[0].id, first);
    assert!(can(&tree, "tasks"));
    assert!(!tree.store.promote("a", &tasks[0].id).unwrap().is_empty());
    assert!(can(&tree, "promotions"));
    tree.close();
}

fn in_a_copy(name: &str) -> (Tree, String, crate::project::Folder) {
    use crowbar_protocol::lever::{CreateProjectCopy, ProjectCopy};
    let tree = Tree::new(name);
    let store = &tree.store;
    let copies = store.copies_directory().unwrap();
    let path = copies.join("copy-1").to_str().unwrap().to_owned();
    let copy: ProjectCopy = serde_json::from_value(serde_json::json!({
        "id":"copy-1","project":"p","key":"first","start":"current",
        "source":{"path":"/work/Notes","identity":"source"},"working":{"path":path,"identity":"working"},
        "created_at":4,"files":0,"bytes":0,"exclusions":[],
    }))
    .unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES ('p','Notes');
             INSERT INTO project_folders(project,path,identity,main) VALUES ('p','/work/Notes','source',1);",
        )
        .unwrap();
    let request = CreateProjectCopy {
        project: "p".into(),
        key: "first".into(),
        folder: None,
        start: copy.start.clone(),
        branch: None,
        exclude: Vec::new(),
        compare_with: None,
    };
    store.save_copy(&request, &copy).unwrap();
    let folder = crate::project::Folder {
        path: path.clone(),
        identity: "working".into(),
    };
    let fingerprint = crate::project::FolderFingerprint::checked(std::slice::from_ref(&folder));
    store
        .conn
        .execute(
            "UPDATE threads SET cwd=?1,copy_id='copy-1',project_id='p',project_state='chosen' WHERE id='top'",
            [&path],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO thread_launches (thread,folder_identity,folder_fingerprint,configured_access,receipt)
             VALUES ('top','working',?1,0,'{}')",
            [fingerprint],
        )
        .unwrap();
    (tree, path, folder)
}

#[test]
fn a_folder_is_in_a_delegates_copy_only_when_the_copy_came_through_a_giver() {
    let (tree, path, _) = in_a_copy("delegates-copy");
    let below = format!("{path}/parts");
    let found = |folder: &str| {
        let copy = tree.store.delegates_copy(folder).unwrap()?;
        assert_eq!(copy.from, std::slice::from_ref(&copy.source));
        Some((copy.working.path, copy.source.path))
    };
    for folder in [path.as_str(), &below, "/work/Notes"] {
        assert_eq!(found(folder), None, "{folder}");
    }
    tree.store
        .conn
        .execute(
            "UPDATE project_copies SET details=json_set(details,'$.from',json_array(json_extract(details,'$.source')))",
            [],
        )
        .unwrap();
    for folder in [path.as_str(), &below] {
        assert_eq!(found(folder), Some((path.clone(), "/work/Notes".into())), "{folder}");
    }
    let around = format!("{path}/../copy-1");
    for folder in [
        "/work/Notes",
        &around,
        &format!("{path}0"),
        &path.replace("copy-1", "copy-2"),
    ] {
        assert_eq!(found(folder), None, "{folder}");
    }
    tree.close();
}

#[test]
fn a_delegate_at_any_level_works_in_the_copy_of_the_thread_above_that_owns_it() {
    let (tree, path, folder) = in_a_copy("branch-copy");
    let give = |parent: &str, child: &str| {
        let folder = CheckedFolder {
            cwd: path.clone(),
            identity: "working".into(),
        };
        let plan = limited(child, DelegateAccess::Commands);
        let (_, tasks) = tree
            .store
            .begin_group(
                &tree.request(parent, 1, &TaskReport::Each),
                &folder,
                &[plan],
                admission(false, 12),
            )
            .unwrap();
        tasks[0].id.clone()
    };
    let first = give("top", "a");
    give("a", "b");
    give("b", "c");
    let elsewhere = crate::project::Folder {
        path: path.replace("copy-1", "copy-2"),
        ..folder.clone()
    };
    let check = |children: &[&str]| {
        for child in children {
            assert_eq!(tree.store.copy_owner(child).unwrap().as_deref(), Some("top"), "{child}");
            let matches = |folder: &crate::project::Folder| {
                tree.store.catalog_folder_matches(child, std::slice::from_ref(folder))
            };
            assert!(matches(&folder).unwrap(), "{child}");
            assert!(!matches!(matches(&elsewhere), Ok(true)), "{child}");
            let (copy, whole) = tree.store.copy_for_thread(child).unwrap().unwrap();
            assert_eq!((copy.id.as_str(), whole), ("copy-1", true), "{child}");
        }
    };
    check(&["a", "b", "c"]);
    tree.store
        .conn
        .execute("UPDATE threads SET mode='read-only+never' WHERE mode IS NULL", [])
        .unwrap();
    assert!(!tree.store.promote("a", &first).unwrap().is_empty());
    check(&["a", "b", "c"]);
    tree.store
        .conn
        .execute("UPDATE threads SET cwd='/work/Notes',copy_id=NULL WHERE id='top'", [])
        .unwrap();
    assert_eq!(tree.store.copy_owner("c").unwrap(), None);
    tree.close();
}

#[test]
fn a_store_whose_links_repeat_is_refused_and_does_not_hang() {
    let tree = Tree::new("branch-cycle");
    let a = tree.give("top", &["a"]).remove(0);
    tree.give("a", &["b"]);
    tree.store
        .conn
        .execute(
            "UPDATE task_groups SET parent_thread='b' WHERE id=?1",
            [tree.group_of(&a)],
        )
        .unwrap();
    assert!(tree.store.lineage("a").is_err());
    assert!(tree.try_give("a", &["c"], &TaskReport::Each).is_err());
    assert_eq!(tree.store.active_in_branch("a").unwrap().len(), 2);
    tree.close();
}

#[test]
fn following_a_branch_never_reads_every_task() {
    let tree = Tree::new("branch-plan");
    thread_local! {
        static SEEN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    tree.store.conn.trace_v2(
        rusqlite::trace::TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event| {
            if let rusqlite::trace::TraceEvent::Profile(statement, _) = event {
                SEEN.with_borrow_mut(|seen| seen.push(statement.sql().into_owned()));
            }
        }),
    );
    tree.store.places_taken("top").unwrap();
    tree.store.tasks_to_finish().unwrap();
    assert!(tree.store.finish_task("top", 1, 1).unwrap().finished().is_none());
    tree.store.active_task_for_child("top").unwrap();
    let queries = SEEN.take();
    assert!(queries.len() >= 5);
    for query in &queries {
        let mut plan = tree.store.conn.prepare(&format!("EXPLAIN QUERY PLAN {query}")).unwrap();
        let count = plan.parameter_count();
        let steps: Vec<String> = plan
            .query_map(rusqlite::params_from_iter(vec!["1"; count]), |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for step in &steps {
            let table = step.strip_prefix("SCAN ").unwrap_or_default();
            let whole = ["t", "g", "c", "o"].contains(&table) && !steps.contains(&format!("CO-ROUTINE {table}"));
            assert!(!whole, "{query}\n{steps:#?}");
        }
    }
    tree.close();
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Give(&'static [&'static [u32]], bool),
    Start,
    End,
    Fail,
    Crash,
    Stop,
    StopTurn,
    Cancel,
    StopGroup(bool),
    Promote,
    FollowUp,
    Deliver,
    Recover,
    Limit(u8, u8),
    Restart,
}

const ORDERS: &[&[&[u32]]] = &[
    &[&[]],
    &[&[], &[]],
    &[&[], &[], &[]],
    &[&[], &[1]],
    &[&[], &[], &[1, 2]],
    &[&[], &[1], &[2]],
    &[&[], &[], &[1]],
];

fn acts() -> impl Strategy<Value = (Act, prop::sample::Index)> {
    let act = prop_oneof![
        6 => (prop::sample::select(ORDERS), any::<bool>()).prop_map(|(orders, limited)| Act::Give(orders, limited)),
        3 => Just(Act::Start),
        3 => Just(Act::End),
        1 => Just(Act::Fail),
        2 => Just(Act::Crash),
        1 => Just(Act::Stop),
        1 => Just(Act::StopTurn),
        1 => Just(Act::Cancel),
        1 => any::<bool>().prop_map(Act::StopGroup),
        1 => Just(Act::Promote),
        2 => Just(Act::FollowUp),
        3 => Just(Act::Deliver),
        4 => Just(Act::Recover),
        2 => (1..=5u8, prop_oneof![2..=5u8, 1..=16u8]).prop_map(|(levels, active)| Act::Limit(levels, active)),
        1 => Just(Act::Restart),
    ];
    (act, any::<prop::sample::Index>())
}

fn taken(tree: &Tree, thread: &str) -> (usize, usize, usize) {
    let parents = tree.parents();
    let above = above(&parents, thread);
    let origin = above.last().map_or(thread, String::as_str);
    let working = tree.at_work();
    let active = |of: &dyn Fn(&str, &str) -> bool| {
        parents
            .iter()
            .filter(|(child, parent)| working.contains(*child) && of(child, parent))
            .count()
    };
    let own = active(&|_, parent| parent == thread);
    let branch = active(&|child, _| self::above(&parents, child).last().is_some_and(|top| top == origin));
    assert_eq!(tree.store.active_in_branch(origin).unwrap().len(), branch);
    (above.len(), own, branch)
}

fn check_recovery(tree: &Tree, at: prop::sample::Index) -> Option<String> {
    let rows = tree.rows();
    let recoverable: Vec<_> = rows
        .iter()
        .filter(|(_, row)| row.state == "interrupted")
        .filter_map(|(id, row)| {
            let tasks = tree.store.group_tasks(&row.parent, &row.group).unwrap();
            let task = tasks.iter().find(|task| task.id == *id).unwrap();
            let one = RecoveryAction::for_task(task)?;
            [RecoveryAction::ResumeRemaining {}, one].iter().find_map(|action| {
                let request = action.request(&row.parent, &tasks)?;
                let plan = tree.store.recovery_plan(&request, &folder()).unwrap()?;
                Some((request, plan))
            })
        })
        .collect();
    if recoverable.is_empty() {
        return None;
    }
    let (request, plan) = at.get(&recoverable);
    let limits = tree.limits.get();
    let count = plan.turns.len();
    let (_, own, branch) = taken(tree, &request.thread);
    let fits = own + count <= MAX_ACTIVE_DELEGATES && branch + count <= limits.active;
    let went_on = tree.store.recover_assignments(
        request,
        &folder(),
        plan,
        Admission {
            limits,
            ..admission(true, 31)
        },
    );
    assert_eq!(
        went_on.is_ok(),
        fits,
        "{request:?} {limits:?} own {own} branch {branch}"
    );
    let after = tree.rows();
    if fits {
        assert!(plan.turns.iter().all(|turn| after[&turn.task].open()));
        assert_eq!(taken(tree, &request.thread).1, own + count);
    } else {
        assert_eq!(after, rows);
    }
    fits.then(|| request.group.clone())
}

fn check_give(tree: &Tree, thread: &str, orders: &[&[u32]], next: &mut usize) {
    let count = orders.len();
    let limits = tree.limits.get();
    let (level, own, branch) = taken(tree, thread);
    let turn = tree.last_turn(thread) as i64;
    let stopped = tree.rows().values().any(|row| {
        let harness = (row.turn + 1..=turn).all(|turn| {
            tree.store
                .conn
                .query_row(
                    "SELECT origin IS 'harness' FROM turns WHERE thread_id=?1 AND turn_number=?2",
                    params![thread, turn],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
        });
        row.child == thread && row.open() && row.stopped.is_some() && harness
    });
    let fits = level < usize::from(limits.levels)
        && own + count <= MAX_ACTIVE_DELEGATES
        && branch + count <= limits.active
        && !stopped;
    let children: Vec<_> = (0..count).map(|n| format!("c{}", *next + n)).collect();
    let children: Vec<_> = children.iter().map(String::as_str).collect();
    let before = tree.rows();
    let report = if *next % 2 == 0 {
        TaskReport::Each
    } else {
        TaskReport::Group
    };
    let given = tree.try_give_in_order(thread, &children, orders, &report);
    assert_eq!(
        given.is_ok(),
        fits,
        "{thread} {limits:?} own {own} branch {branch} {given:?}"
    );
    if fits {
        *next += count;
        assert_eq!(tree.store.lineage(children[0]).unwrap().level as usize, level + 1);
    } else {
        assert_eq!(tree.rows(), before);
    }
}

fn check_stop(tree: &Tree, task: &str, group: Option<bool>) {
    let before = tree.rows();
    let independent = tree.independent();
    let row = before[task].clone();
    let mut expected: BTreeSet<String> = BTreeSet::new();
    let mut silent: BTreeSet<String> = BTreeSet::new();
    let roots: Vec<String> = match group {
        None => vec![task.to_owned()],
        Some(_) => before
            .iter()
            .filter(|(_, other)| other.group == row.group)
            .map(|(id, _)| id.clone())
            .collect(),
    };
    match group {
        None => {
            if row.open() && !row.began() {
                tree.store.cancel_waiting(task, 26).unwrap();
                let after = tree.rows();
                assert_eq!(after[task].stopped.as_deref(), Some("task"));
                for (id, was) in before.iter().filter(|(_, was)| was.group != row.group || was.began()) {
                    assert_eq!((&after[id].state, &after[id].stopped), (&was.state, &was.stopped));
                }
                return;
            }
            if row.open() && !independent.contains(&row.child) {
                tree.store.cancel_task(&tree.child(task)).unwrap();
                expected.insert(task.to_owned());
                expected.extend(given_under(&before, &independent, task));
            }
        }
        Some(by_person) => {
            let Some(stop) = tree.store.group_to_stop(&row.parent, &row.group, by_person).unwrap() else {
                return;
            };
            let already = tree
                .store
                .group_tasks(&row.parent, &row.group)
                .unwrap()
                .iter()
                .any(|task| task.group_stopped);
            tree.store.stop_group(&stop, 26).unwrap();
            if !already && row.delivery != "delivered" {
                for root in roots.iter().filter(|root| !independent.contains(&before[*root].child)) {
                    expected.insert(root.clone());
                    expected.extend(given_under(&before, &independent, root));
                }
                let open = |ids: &BTreeSet<String>| -> BTreeSet<String> {
                    let open = ids.iter().filter(|id| before[*id].open() && before[*id].began());
                    open.map(|id| before[id].child.clone()).collect()
                };
                let planned: BTreeSet<_> = stop.children.iter().map(|child| child.thread.clone()).collect();
                if by_person {
                    let stopped = open(&expected);
                    let parents = tree.parents();
                    for (id, other) in &before {
                        let above = above(&parents, &other.child);
                        if above.iter().any(|thread| stopped.contains(thread)) {
                            expected.insert(id.clone());
                            silent.insert(other.child.clone());
                        }
                    }
                    silent.extend(stopped);
                    let planned = planned.into_iter().chain(stop.attached).collect();
                    assert!(open(&expected).is_subset(&planned), "{planned:?}");
                } else {
                    assert_eq!(planned, open(&expected));
                }
            }
        }
    }
    let after = tree.rows();
    for (id, was) in &before {
        let now = &after[id];
        if expected.contains(id) && was.open() {
            assert!(now.stopped.is_some(), "{id} goes on");
        } else if now.stopped != was.stopped {
            let waited = |row: &Row| row.within.as_ref() == Some(id) && row.delivery == "suppressed";
            assert!(after.values().any(waited), "{id} was stopped");
        }
        if was.within.as_ref().is_some_and(|giver| expected.contains(giver)) || silent.contains(&was.parent) {
            assert!(
                !matches!(now.delivery.as_str(), "collecting" | "ready" | "held"),
                "{id} still reports"
            );
        } else if now.delivery != was.delivery {
            let own = group.is_some() && was.group == row.group;
            assert!(own, "{id} no longer reports");
        }
    }
}

fn check_stop_of_turn(tree: &Tree, thread: &str, at: prop::sample::Index) {
    let last = tree.last_turn(thread);
    let turn = 1 + at.index(last as usize) as u64;
    let before = tree.rows();
    let independent = tree.independent();
    let mut given = BTreeSet::new();
    for (id, row) in &before {
        if row.parent == thread && row.given_in == turn as i64 && !independent.contains(&row.child) {
            given.insert(id.clone());
            given.extend(given_under(&before, &independent, id));
        }
    }
    let named = tree.store.attached_children(thread, Some(turn)).unwrap();
    let whole = tree.store.attached_children(thread, None).unwrap();
    assert!(named.iter().all(|child| whole.contains(child)), "{named:?} {whole:?}");
    let from = (turn != last).then_some(turn);
    tree.store.stop_tasks(Some(thread), Some(turn), from).unwrap();
    for (id, row) in tree.rows().iter().filter(|(_, row)| row.open()) {
        let reached = given.contains(id) || named.contains(&row.child);
        assert!(
            !reached || row.stopped.is_some(),
            "{id} goes on after turn {turn}: {row:?}"
        );
    }
}

fn check_group_goes_on_or_asks(tree: &Tree, row: &Row) {
    let tasks = tree.store.group_tasks(&row.parent, &row.group).unwrap();
    let goes_on = tasks.iter().any(|task| task.state == TaskState::Working);
    let offered = |action: RecoveryAction| {
        let request = action.request(&row.parent, &tasks)?;
        tree.store.recovery_plan(&request, &folder()).unwrap()
    };
    let decision = std::iter::once(RecoveryAction::ReturnResults {})
        .chain(tasks.iter().filter_map(RecoveryAction::for_task))
        .find_map(offered);
    assert!(goes_on || decision.is_some(), "nobody can decide about {tasks:#?}");
}

fn check_waiting(tree: &Tree, undecided: &BTreeSet<String>) {
    let rows = tree.rows();
    let before =
        "SELECT group_concat(p.state) FROM task_prerequisites d JOIN tasks p ON p.id=d.prerequisite WHERE d.task=?1";
    let mut due = BTreeSet::new();
    let mut broken_off = BTreeSet::new();
    for (id, row) in rows.iter().filter(|(_, row)| row.state == "starting") {
        assert!(
            matches!(row.delivery.as_str(), "collecting" | "held") && row.stopped.is_none(),
            "{row:?}"
        );
        let states = tree.text(before, id);
        let giver = row.within.as_ref().map(|giver| rows[giver].state.as_str());
        assert!(
            !["failed", "stopped", "refused"]
                .iter()
                .any(|lost| states.contains(lost)),
            "{states}"
        );
        let stopped = tree.text(
            "SELECT CAST(waits_stopped AS TEXT) FROM threads WHERE id=?1",
            &row.parent,
        ) == "1";
        if stopped || states.split(',').any(|state| state != "done") {
            continue;
        }
        if matches!(giver, Some("interrupted" | "stopped")) {
            broken_off.insert(id.clone());
        } else {
            due.insert(id.clone());
        }
    }
    let ready: BTreeSet<_> = tree
        .store
        .due_tasks()
        .unwrap()
        .into_iter()
        .map(|one| one.task.id)
        .collect();
    assert!(due.is_subset(&ready), "{due:?} {ready:?}");
    for id in ready.difference(&due) {
        assert!(broken_off.contains(id) && !undecided.contains(&rows[id].group), "{id}");
    }
    for id in broken_off.difference(&ready) {
        check_group_goes_on_or_asks(tree, &rows[id]);
    }
    for (id, row) in rows.iter().filter(|(_, row)| undecided.contains(&row.group)) {
        assert!(
            !matches!(tree.arrival(id).as_str(), "next" | "later"),
            "{row:?} comes back undecided"
        );
    }
}

fn check_tree(tree: &Tree) {
    let parents = tree.parents();
    let working = tree.at_work();
    let rows = tree.rows();
    let mut branches: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for child in parents.keys() {
        let above = above(&parents, child);
        if !rows.contains_key(child) {
            assert_eq!(tree.store.threads_above(child).unwrap(), above);
        }
        if working.contains(child) {
            branches
                .entry(above.last().unwrap().clone())
                .or_default()
                .insert(child.clone());
        }
    }
    for (origin, active) in branches {
        let counted = tree.store.active_in_branch(&origin).unwrap();
        assert_eq!(counted.into_iter().collect::<BTreeSet<_>>(), active);
    }
    for (id, row) in rows.iter().filter(|(_, row)| !row.open()) {
        if matches!(row.state.as_str(), "done" | "failed") {
            assert!(
                !rows.values().any(|given| given.within.as_ref() == Some(id)
                    && matches!(given.delivery.as_str(), "collecting" | "ready" | "held")),
                "{id} ended while results could still return"
            );
        }
    }
}

fn perform(
    tree: &mut Tree,
    act: Act,
    thread: &str,
    at: prop::sample::Index,
    next: &mut usize,
    undecided: &mut BTreeSet<String>,
) {
    let tasks: Vec<_> = tree.rows().into_keys().collect();
    let task = (!tasks.is_empty()).then(|| at.get(&tasks).clone());
    match act {
        Act::Start => {
            let due = tree.store.due_tasks().unwrap().len();
            assert_eq!(tree.start().len(), due);
        }
        Act::Give(orders, limited) => {
            let mode = tree.store.thread_meta(thread).unwrap().unwrap().mode;
            tree.limited = limited || mode.starts_with("read-only");
            check_give(tree, thread, orders, next);
            tree.keep_sessions();
        }
        Act::Recover => {
            if let Some(group) = check_recovery(tree, at) {
                undecided.remove(&group);
            }
        }
        Act::End if tree.works(thread) => tree.end_turn(thread, &TurnState::Done),
        Act::Fail if tree.works(thread) => tree.end_turn(thread, &TurnState::Failed),
        Act::Crash if tree.works(thread) => tree.end_turn(thread, &TurnState::Interrupted),
        Act::FollowUp if !tree.works(thread) => {
            tree.follow_up(thread);
        }
        Act::Stop => {
            let children = tree.store.attached_children(thread, None).unwrap();
            tree.store.stop_tasks(Some(thread), None, None).unwrap();
            let rows = tree.rows();
            for row in rows.values().filter(|row| row.open()) {
                if row.child == thread || children.contains(&row.child) {
                    assert!(row.stopped.is_some(), "{row:?}");
                }
            }
        }
        Act::StopTurn => check_stop_of_turn(tree, thread, at),
        Act::Cancel => {
            if let Some(task) = &task {
                check_stop(tree, task, None);
            }
        }
        Act::StopGroup(by_person) => {
            if let Some(task) = &task {
                check_stop(tree, task, Some(by_person));
            }
        }
        Act::Promote => {
            if let Some(task) = task.as_ref().filter(|task| tree.rows()[*task].began()) {
                let child = tree.child(task).thread;
                tree.store.promote(&child, task).unwrap();
            }
        }
        Act::Limit(levels, active) => tree.limits.set(BranchLimits {
            levels,
            active: active.into(),
        }),
        Act::Restart => {
            tree.reopen();
            *undecided = tree.rows().into_values().map(|row| row.group).collect();
        }
        Act::Deliver => {
            tree.deliver(thread);
        }
        Act::End | Act::Fail | Act::Crash | Act::FollowUp => {}
    }
    tree.settle();
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Act(Act),
    Read,
    Close,
}

fn steps() -> impl Strategy<Value = (Step, prop::sample::Index)> {
    let act = prop_oneof![
        6 => (prop::sample::select(ORDERS), any::<bool>()).prop_map(|(orders, limited)| Act::Give(orders, limited)),
        3 => Just(Act::Start),
        4 => Just(Act::End),
        4 => Just(Act::Crash),
        1 => Just(Act::FollowUp),
        4 => Just(Act::Deliver),
        4 => Just(Act::Recover),
        1 => Just(Act::Restart),
        1 => Just(Act::Promote),
        1 => Just(Act::StopGroup(true)),
    ];
    let step = prop_oneof![29 => act.prop_map(Step::Act), 8 => Just(Step::Read), 1 => Just(Step::Close)];
    (step, any::<prop::sample::Index>())
}

fn read_a_result(tree: &Tree, at: prop::sample::Index) {
    let rows = tree.rows();
    let ended = || rows.iter().filter(|(_, row)| !row.open() && tree.works(&row.parent));
    let mut readable: Vec<_> = ended().filter(|(_, row)| row.state == "interrupted").collect();
    if readable.is_empty() {
        readable = ended().collect();
    }
    if !readable.is_empty() {
        let (task, row) = at.get(&readable);
        let turn = tree.last_turn(&row.parent);
        tree.store.result_read(&row.parent, task, turn, true, 30).unwrap();
    }
}

fn close_group(tree: &Tree, row: &Row) -> bool {
    let tasks = tree.store.group_tasks(&row.parent, &row.group).unwrap();
    let request = (RecoveryAction::ReturnResults {}).request(&row.parent, &tasks);
    let Some(request) = request.filter(|_| !tree.works(&row.parent)) else {
        return false;
    };
    let Some(plan) = tree.store.recovery_plan(&request, &folder()).unwrap() else {
        return false;
    };
    let limits = tree.limits.get();
    tree.store
        .recover_assignments(
            &request,
            &folder(),
            &plan,
            Admission {
                limits,
                ..admission(true, 31)
            },
        )
        .unwrap();
    true
}

pub(super) fn check_nothing_is_lost(tree: &Tree, brought_back: &BTreeSet<String>) {
    let rows = tree.rows();
    let not_arrived = tree.names(
        "SELECT m.id FROM tasks t JOIN task_groups g ON g.within_task=t.id JOIN tasks m ON m.group_id=g.id
         WHERE t.state IN ('done','failed') AND g.delivery IN ('collecting','ready','held') AND m.state<>'refused'
           AND m.read_turn IS NULL AND m.return_turn IS NULL",
    );
    for id in &not_arrived {
        assert!(brought_back.contains(id), "an answer left without {id}\n{rows:#?}");
        if tree.arrival(id) == "on-hold" {
            check_group_goes_on_or_asks(tree, &rows[id]);
        }
    }
}

pub(super) fn brought_back_after_the_answer(tree: &Tree, before: &BTreeMap<String, Row>) -> BTreeSet<String> {
    let rows = tree.rows();
    let resumed = |id: &String, row: &Row| row.open() && before.get(id).is_some_and(|was| !was.open());
    let answered = |row: &Row| {
        let giver = row.within.as_ref().and_then(|giver| before.get(giver));
        giver.is_some_and(|giver| matches!(giver.state.as_str(), "done" | "failed"))
    };
    let found = rows.iter().filter(|(id, row)| resumed(id, row) && answered(row));
    found.map(|(id, _)| id.clone()).collect()
}

fn run_until_quiet(tree: &Tree) {
    for _ in 0..400 {
        let mut moved = !tree.start().is_empty();
        for thread in tree.threads() {
            if tree.works(&thread) {
                tree.end_turn(&thread, &TurnState::Done);
                moved = true;
            }
        }
        tree.settle();
        for thread in tree.threads() {
            moved |= tree.deliver(&thread).is_some();
        }
        if !moved {
            return;
        }
    }
    panic!("work never comes to rest\n{:#?}", tree.rows());
}

pub(super) fn check_every_wait_is_shown(tree: &Tree) {
    let rows = tree.rows();
    let independent = tree.independent();
    let on_hold = tree.store.answers_on_hold().unwrap();
    let undecided = tree.store.tasks_ready_under_broken_off_work().unwrap();
    let undecided: BTreeSet<_> = undecided.into_iter().map(|one| one.task.id).collect();
    for (id, row) in rows.iter().filter(|(_, row)| row.open() && row.began()) {
        let below = given_under(&rows, &independent, id);
        let needs_the_person = on_hold.contains(&row.child)
            || below
                .iter()
                .any(|task| on_hold.contains(&rows[task].child) || undecided.contains(task));
        let waits_for_an_independent_thread = rows.values().any(|given| {
            let giver = given.within.as_ref();
            giver.is_some_and(|giver| giver == id || below.contains(giver))
                && given.open()
                && given.delivery != "suppressed"
                && independent.contains(&given.child)
        });
        assert!(
            needs_the_person || waits_for_an_independent_thread,
            "{id} waits in silence\n{rows:#?}"
        );
        if needs_the_person {
            assert!(tree.summary(id).waiting, "{id} does not say that it waits\n{rows:#?}");
        }
    }
}

fn check_decisions_end_every_wait(tree: &Tree) {
    let held = |tree: &Tree| {
        let rows = tree.rows().into_values();
        rows.filter(|row| row.delivery == "held").collect::<Vec<_>>()
    };
    while held(tree).iter().any(|row| close_group(tree, row)) {
        run_until_quiet(tree);
    }
    let rows = tree.rows();
    for (id, row) in &rows {
        assert!(!row.open(), "{id} never ends\n{rows:#?}");
        let silent = row.delivery == "suppressed" || row.state == "refused";
        assert!(silent || tree.arrival(id) == "arrived", "{id} never arrives\n{rows:#?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn every_branch_keeps_its_limits_its_shape_and_the_reach_of_a_stop(
        acts in prop::collection::vec(acts(), 1..40),
    ) {
        let mut tree = Tree::new("branch-random");
        let mut next = 0;
        let mut undecided = BTreeSet::new();
        for (act, at) in acts {
            let thread = at.get(&tree.threads()).clone();
            let before = tree.rows();
            perform(&mut tree, act, &thread, at, &mut next, &mut undecided);
            let after = tree.rows();
            let broke_off = |id: &String| !after[id].open() && before.get(id).is_none_or(Row::open)
                && matches!(after[id].state.as_str(), "interrupted" | "stopped");
            undecided.extend(after.values().filter(|row| row.within.as_ref().is_some_and(broke_off)).map(|row| row.group.clone()));
            check_tree(&tree);
            check_waiting(&tree, &undecided);
        }
        tree.close();
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn a_read_of_interrupted_work_loses_no_result_and_leaves_no_wait_the_person_cannot_see_and_end(
        orders in prop::sample::select(ORDERS),
        limited in any::<bool>(),
        together in any::<bool>(),
        steps in prop::collection::vec(steps(), 1..24),
    ) {
        let mut tree = Tree::new("branch-reads");
        tree.limits.set(BranchLimits { levels: 4, active: 12 });
        tree.limited = limited;
        tree.give("top", &["middle"]);
        tree.limited = true;
        let report = if together { TaskReport::Group } else { TaskReport::Each };
        tree.try_give_in_order("middle", &["first", "second", "third"][..orders.len()], orders, &report).unwrap();
        tree.keep_sessions();
        tree.end("first", &TurnState::Interrupted);
        let mut next = 0;
        let mut undecided = BTreeSet::new();
        let mut brought_back = BTreeSet::new();
        for (step, at) in steps {
            let before = tree.rows();
            let threads = tree.threads();
            let busy: Vec<_> = threads.iter().filter(|thread| *thread != "top" && tree.works(thread)).cloned().collect();
            match step {
                Step::Act(act @ (Act::Give(..) | Act::End | Act::Crash)) => if !busy.is_empty() {
                    perform(&mut tree, act, at.get(&busy), at, &mut next, &mut undecided);
                },
                Step::Act(act) => perform(&mut tree, act, at.get(&threads), at, &mut next, &mut undecided),
                Step::Read => read_a_result(&tree, at),
                Step::Close => {
                    let rows: Vec<_> = tree.rows().into_values().collect();
                    close_group(&tree, at.get(&rows));
                }
            }
            tree.settle();
            brought_back.extend(brought_back_after_the_answer(&tree, &before));
            check_nothing_is_lost(&tree, &brought_back);
        }
        run_until_quiet(&tree);
        check_every_wait_is_shown(&tree);
        check_decisions_end_every_wait(&tree);
        tree.close();
    }
}

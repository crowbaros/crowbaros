use super::limits::{limited, ordinary, task};
use super::*;
use crate::store::{CheckedFolder, DelegateGroup, DelegatePlan, FinishedTask, SavedAccess, TaskResultPage, TaskReturn};
use crowbar_protocol::lever::{
    DecisionLink, DecisionTarget, DelegateAccess, DelegateOutcome, DelegateReceipt, RecoverTasks, RecoveryAction,
    RecoveryState, StartNeed, TaskReport, TaskState, TaskSummary,
};
use rusqlite::{params_from_iter, types::Value};
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;

mod project_queue;

const LIMITED: DelegateAccess = DelegateAccess::Commands;
const PARENT: DelegateAccess = DelegateAccess::Parent;

pub(super) fn folder() -> CheckedFolder {
    CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    }
}

fn started(child: &str, access: DelegateAccess) -> DelegatePlan {
    if access.limited() {
        limited(child, access)
    } else {
        ordinary(child, "full-access")
    }
}

pub(super) fn request(parent: &str, key: &str, report: &TaskReport, orders: &[&[u32]]) -> DelegateGroup {
    let mut request = task();
    request.thread = parent.into();
    request.key = key.into();
    request.report = report.clone();
    let assignment = request.assignments.remove(0);
    for (index, after) in orders.iter().enumerate() {
        let mut assignment = assignment.clone();
        assignment.purpose = Some(format!("Step {}", index + 1));
        assignment.after = after.to_vec();
        request.assignments.push(assignment);
    }
    request
}

const LESS: &str = "This task gets less than was chosen.";

pub(super) fn plans(request: &DelegateGroup, access: DelegateAccess) -> Vec<DelegatePlan> {
    let plan = |(index, choice): (usize, &crowbar_protocol::lever::Assignment)| {
        let plan = started(&format!("{}-{}", request.key, index + 1), access);
        if choice.after.is_empty() {
            plan
        } else {
            DelegatePlan::Waits {
                access,
                mode: plan.mode(),
                tools: plan.tools(),
                allowed: true,
                why: Some(LESS),
                copy: None,
            }
        }
    };
    request.assignments.iter().enumerate().map(plan).collect()
}

fn give(
    store: &Store,
    request: &DelegateGroup,
    access: DelegateAccess,
) -> Result<(DelegateReceipt, Vec<TaskSummary>), String> {
    store.begin_group(request, &folder(), &plans(request, access), admission(true, 12))
}

pub(super) fn end(store: &Store, task: &TaskSummary, state: &TurnState, now: i64) -> Option<FinishedTask> {
    let child = task.child.as_ref().filter(|_| task.state == TaskState::Working)?;
    store.finish_turn(&child.thread, child.turn, state, None, now).unwrap();
    store.finish_task(&child.thread, child.turn, now).unwrap().finished()
}

fn recover(store: &Store, request: Option<RecoverTasks>, now: i64) -> bool {
    let Some(request) = request else { return false };
    let Some(plan) = store.recovery_plan(&request, &folder()).unwrap() else {
        return false;
    };
    store
        .recover_assignments(&request, &folder(), &plan, admission(true, now))
        .unwrap();
    true
}

fn text(store: &Store, sql: &str) -> String {
    let mut query = store.conn.prepare_cached(sql).unwrap();
    let columns = query.column_count();
    let mut rows = query.query([]).unwrap();
    let mut text = String::new();
    while let Some(row) = rows.next().unwrap() {
        for column in 0..columns {
            let _ = write!(text, "{:?} ", row.get_ref(column).unwrap());
        }
        text.push('\n');
    }
    text
}

fn store_for(name: &str) -> Store {
    let store = store_in_temp(&format!("order-{name}"));
    store.conn.set_prepared_statement_cache_capacity(256);
    store.conn.execute_batch("PRAGMA synchronous=OFF").unwrap();
    store
}

struct Saved(Vec<Vec<Vec<Value>>>);

impl Saved {
    const TABLES: [&str; 6] = [
        "threads",
        "turns",
        "task_groups",
        "tasks",
        "waiting_tasks",
        "task_prerequisites",
    ];

    fn of(store: &Store) -> Self {
        let rows = |table: &&str| {
            let mut query = store.conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = query.column_count();
            query
                .query_map([], |row| (0..columns).map(|column| row.get(column)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        Self(Self::TABLES.iter().map(rows).collect())
    }

    fn put_back(&self, store: &Store) {
        store
            .all_or_none("put the saved rows back", || {
                let conn = &store.conn;
                for table in Self::TABLES.iter().rev() {
                    conn.prepare_cached(&format!("DELETE FROM {table}"))
                        .unwrap()
                        .execute([])
                        .unwrap();
                }
                for (table, rows) in Self::TABLES.iter().zip(&self.0) {
                    for row in rows {
                        let marks = vec!["?"; row.len()].join(",");
                        conn.prepare_cached(&format!("INSERT INTO {table} VALUES ({marks})"))
                            .unwrap()
                            .execute(params_from_iter(row))
                            .unwrap();
                    }
                }
                conn.execute_batch("DELETE FROM changed_waits; DELETE FROM changed_recoveries;")
                    .unwrap();
                Ok(())
            })
            .unwrap();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    EndsWell(usize),
    Fails(usize),
    Lost,
    HeldBack,
    Read(usize),
    StopAbove,
    ResumeAbove,
    HeldOut,
    Start,
    Cancel,
    Stop,
    StopGroup,
    Close,
    Resume,
    Restart,
}

const HOLDS: [Step; 2] = [Step::Lost, Step::HeldBack];
const ABOVE: [Step; 6] = [
    Step::Lost,
    Step::Read(0),
    Step::Read(1),
    Step::Read(2),
    Step::StopAbove,
    Step::ResumeAbove,
];

const STEPS: [Step; 12] = [
    Step::EndsWell(0),
    Step::EndsWell(1),
    Step::EndsWell(2),
    Step::Fails(0),
    Step::HeldOut,
    Step::Start,
    Step::Cancel,
    Step::Stop,
    Step::StopGroup,
    Step::Close,
    Step::Resume,
    Step::Restart,
];

#[derive(Clone, Copy)]
struct Past {
    stopped: bool,
    undecided: bool,
    now: i64,
}

struct Life {
    store: Store,
    access: DelegateAccess,
    parent: &'static str,
    own: Option<String>,
    group: String,
    past: Past,
}

impl Life {
    fn new(report: &TaskReport, access: DelegateAccess, orders: &[&[u32]], within: bool) -> Self {
        let store = store_for("life");
        begin_thread(&store, "parent", "Plan");
        let (parent, own) = if within {
            let above = request("parent", "above", report, &[&[]]);
            let (_, tasks) = give(&store, &above, access).unwrap();
            store
                .conn
                .execute(
                    "UPDATE threads SET session_instance=harness_instance,harness_session_id=id",
                    [],
                )
                .unwrap();
            ("above-1", Some(tasks[0].id.clone()))
        } else {
            store.finish_turn("parent", 1, &TurnState::Done, None, 11).unwrap();
            ("parent", None)
        };
        let request = request(parent, "step", report, orders);
        let (receipt, _) = give(&store, &request, access).unwrap();
        Self {
            store,
            access,
            parent,
            own,
            group: receipt.group,
            past: Past {
                stopped: false,
                undecided: false,
                now: 20,
            },
        }
    }

    fn tasks(&self) -> Vec<TaskSummary> {
        self.store.group_tasks(self.parent, &self.group).unwrap()
    }

    fn own(&self) -> Option<TaskSummary> {
        let own = self.own.as_ref()?;
        let of = "SELECT group_id FROM tasks WHERE id=?1";
        let group: String = self.store.conn.query_row(of, [own], |row| row.get(0)).unwrap();
        self.store.group_tasks("parent", &group).unwrap().pop()
    }

    fn broke_off(&self) -> bool {
        self.own().is_some_and(|own| own.state == TaskState::Interrupted)
    }

    fn state(&self) -> String {
        text(
            &self.store,
            "SELECT t.position,t.state,t.stop_scope,t.child_thread IS NULL,t.id IN (SELECT task FROM waiting_tasks),
                    c.state,c.assignment_start,g.delivery,g.on_hold,g.needs_decision,t.decided,g.stopped,
                    g.recovery_version>0,t.read_turn,(SELECT o.state FROM tasks o WHERE o.id=g.within_task)
             FROM tasks t JOIN task_groups g ON g.id=t.group_id
             LEFT JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn ORDER BY t.position",
        ) + &format!("{} {}", self.past.stopped, self.past.undecided)
    }

    fn takes(&mut self, step: Step, before: &[TaskSummary]) {
        self.past.now += 1;
        let now = self.past.now;
        let last = &before[2];
        let to_come = self.arriving("later");
        let free = !self.past.stopped && !self.past.undecided && last.report == TaskReport::Each;
        let ended: Vec<FinishedTask> = match step {
            Step::EndsWell(index) => end(&self.store, &before[index], &TurnState::Done, now)
                .into_iter()
                .collect(),
            Step::Fails(index) => end(&self.store, &before[index], &TurnState::Failed, now)
                .into_iter()
                .collect(),
            Step::Lost => end(&self.store, &before[0], &TurnState::Interrupted, now)
                .into_iter()
                .collect(),
            Step::HeldBack => {
                let target = TaskReturn {
                    tasks: Vec::new(),
                    recovered: false,
                    parent: self.parent.into(),
                    turn: 1,
                    group: self.group.clone(),
                    instance: "claude-code".into(),
                    cwd: "/tmp".into(),
                };
                self.store.hold_group(&target).unwrap();
                Vec::new()
            }
            Step::Read(index) => {
                let turn = self.store.latest_turn(self.parent).unwrap().unwrap();
                let answers = self.own().is_some_and(|own| own.state == TaskState::Working);
                let read = (turn.1 == TurnState::Working)
                    .then(|| {
                        self.store
                            .result_read(self.parent, &before[index].id, turn.0, true, now)
                            .unwrap()
                    })
                    .flatten();
                let interrupted = before[index].state == TaskState::Interrupted;
                let awaited = last.after.iter().any(|one| one.task == before[index].id);
                if read.is_some() && interrupted && awaited && answers && last.waits_to_start() {
                    let last = &self.tasks()[2];
                    assert!(last.never_started(), "{last:?}");
                }
                read.map_or_default(|read| read.ended)
            }
            Step::StopAbove => {
                self.store.stop_tasks(Some("parent"), None, None).unwrap();
                self.past.stopped = true;
                Vec::new()
            }
            Step::ResumeAbove => {
                if let Some(own) = self.own() {
                    let action = RecoveryAction::for_task(&own);
                    let group = std::slice::from_ref(&own);
                    recover(
                        &self.store,
                        action.and_then(|action| action.request("parent", group)),
                        now,
                    );
                }
                Vec::new()
            }
            Step::HeldOut => {
                let ended = self.store.end_held_out(now).unwrap();
                let tasks = self.tasks();
                let awaited = |task: &&TaskSummary| last.after.iter().any(|before| before.task == task.id);
                for task in tasks.iter().filter(|_| tasks[2].waits_to_start()).filter(awaited) {
                    assert!(
                        task.state.is_active()
                            || task.state == TaskState::Done
                            || RecoveryAction::for_task(task).is_some(),
                        "{task:?}"
                    );
                }
                ended
            }
            Step::Start => {
                let plan = started("step-3", self.access);
                let due = self.store.due_tasks().unwrap();
                assert!(due.is_empty() || !self.broke_off() || !self.past.undecided);
                let begun = self.store.begin_waiting(&last.id, &plan, now, PROJECT_LIMIT).unwrap();
                assert_eq!(due.len(), usize::from(begun.is_some()));
                if let Some((_, task)) = begun {
                    assert!(last.waits_to_start() && !self.past.stopped);
                    assert!(last.after.iter().all(|task| task.state == TaskState::Done));
                    assert_eq!((task.state.as_str(), task.started), ("working", now));
                    assert!(task.supersedes(last) && !last.supersedes(&task));
                }
                Vec::new()
            }
            Step::Cancel => self.store.cancel_waiting(&last.id, now).unwrap(),
            Step::Stop => {
                self.store.stop_tasks(Some(self.parent), None, None).unwrap();
                self.past.stopped = true;
                Vec::new()
            }
            Step::StopGroup => {
                if let Some(stop) = self.store.group_to_stop(self.parent, &self.group, true).unwrap() {
                    self.store.stop_group(&stop, now).unwrap();
                    self.past.stopped = true;
                }
                Vec::new()
            }
            Step::Close => {
                let request = RecoveryAction::ReturnResults {}.request(self.parent, before);
                if recover(&self.store, request, now) {
                    self.past.undecided = false;
                    assert!(self.tasks().iter().all(|task| task.ended.is_some()));
                }
                Vec::new()
            }
            Step::Resume => {
                let request =
                    RecoveryAction::for_task(&before[0]).and_then(|action| action.request(self.parent, before));
                if recover(&self.store, request, now) {
                    self.past.undecided = false;
                }
                Vec::new()
            }
            Step::Restart => {
                Store::open(self.store.path(), now).unwrap().close().unwrap();
                self.past.undecided = true;
                Vec::new()
            }
        };
        for task in &ended {
            let id = &task.assignment.1.id;
            let returns = task.ready.is_some();
            let released = matches!(step, Step::Read(_)) && before[2].report == TaskReport::Group;
            assert!(!returns || released || to_come.contains(id), "{step:?} {id}");
            if free && matches!(step, Step::EndsWell(0 | 1) | Step::Fails(_)) {
                assert!(returns, "{step:?} {id}");
            }
            if before[2].report == TaskReport::Each && matches!(step, Step::EndsWell(_) | Step::Fails(_)) {
                assert_eq!(returns, to_come.contains(id), "{step:?} {id}");
            }
        }
        self.holds(step, last, &ended);
    }

    fn arriving(&self, arrival: &str) -> BTreeSet<String> {
        let mut query = self
            .store
            .conn
            .prepare_cached(
                "SELECT t.id FROM tasks t JOIN task_arrivals a ON a.task=t.id WHERE a.arrival=?1 AND t.group_id=?2",
            )
            .unwrap();
        query
            .query_map([arrival, &self.group], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn holds(&self, step: Step, before: &TaskSummary, ended: &[FinishedTask]) {
        let tasks = self.tasks();
        let last = &tasks[2];
        let count = |sql: &str| -> i64 {
            let mut query = self.store.conn.prepare_cached(sql).unwrap();
            query.query_row([], |row| row.get(0)).unwrap()
        };
        assert!(count("SELECT count(*) FROM turns WHERE thread_id='step-3'") <= 1);
        assert_eq!(count("SELECT count(*) FROM waiting_tasks") == 1, last.child.is_none());
        assert_eq!(last.after.is_empty(), last.child.is_some());
        assert_eq!(last.waits_to_start(), last.state == TaskState::Starting);
        if step == Step::Restart {
            assert_eq!(last.waits_to_start(), before.waits_to_start());
        }
        if self.past.stopped {
            assert!(!last.waits_to_start());
            assert!(ended.iter().all(|task| task.ready.is_none()));
        }
        if self.past.undecided {
            assert!(ended.iter().all(|task| task.ready.is_none()));
            assert!(self.arriving("next").is_empty() && self.arriving("later").is_empty());
            let returning = |task: &TaskSummary| task.recovery.is_some_and(|r| r.state == RecoveryState::Returning);
            assert!(!tasks.iter().any(returning), "{tasks:?}");
            let progress = self.store.task_progress(self.parent, "/tmp").unwrap();
            let read = self.arriving("arrived");
            assert!(
                progress
                    .iter()
                    .all(|task| task.report_suppressed || read.contains(&task.result.task.id))
            );
        }
        let changed = self.store.take_changed_waits().unwrap();
        if step != Step::Restart
            && before.waits_to_start()
            && (&last.state, &last.after) != (&before.state, &before.after)
        {
            assert_eq!(changed, [(self.parent.to_owned(), last.clone())]);
            assert!(last.supersedes(before));
        }
    }
}

#[test]
fn a_waiting_task_starts_once_after_both_have_succeeded_and_nothing_returns_after_a_restart_before_the_person_decides()
{
    std::thread::scope(|scope| {
        for report in [TaskReport::Each, TaskReport::Group] {
            for access in [LIMITED, PARENT] {
                let report = report.clone();
                scope.spawn(move || {
                    let life = Life::new(&report, access, &[&[], &[], &[1, 2]], false);
                    walk_every_life(life, &[], 5);
                });
            }
        }
    });
}

#[test]
fn an_order_a_delegate_gave_keeps_to_what_is_read_resumed_and_stopped_above_it() {
    std::thread::scope(|scope| {
        for report in [TaskReport::Each, TaskReport::Group] {
            for (access, depth) in [(LIMITED, 4), (PARENT, 3)] {
                let report = report.clone();
                scope.spawn(move || {
                    let life = Life::new(&report, access, &[&[], &[], &[1]], true);
                    walk_every_life(life, &ABOVE, depth);
                });
            }
        }
    });
}

#[test]
fn a_task_beside_an_order_releases_what_is_on_hold_but_nothing_returns_after_a_restart() {
    std::thread::scope(|scope| {
        for access in [LIMITED, PARENT] {
            scope.spawn(move || {
                let life = Life::new(&TaskReport::Each, access, &[&[], &[], &[1]], false);
                walk_every_life(life, &HOLDS, 4);
            });
        }
    });
}

fn walk_every_life(mut life: Life, more: &[Step], depth: usize) {
    let mut seen = HashSet::from([life.state()]);
    let mut ahead = vec![(Saved::of(&life.store), life.past)];
    let mut starts = 0;
    for _ in 0..depth {
        for (saved, past) in std::mem::take(&mut ahead) {
            saved.put_back(&life.store);
            life.past = past;
            let before = life.state();
            let tasks = life.tasks();
            for &step in STEPS.iter().chain(more) {
                saved.put_back(&life.store);
                life.past = past;
                life.takes(step, &tasks);
                let after = life.state();
                starts += usize::from(step == Step::Start && after != before);
                if seen.insert(after) {
                    ahead.push((Saved::of(&life.store), life.past));
                }
            }
        }
    }
    assert!(starts > 0 && seen.len() > 50, "{starts} starts, {} states", seen.len());
    discard(life.store);
}

const INTERRUPTED: &str = "UPDATE turns SET state='interrupted',ended_at=20 WHERE thread_id='{child}';
    UPDATE tasks SET state='interrupted',ended_at=20 WHERE id='{task}';
    UPDATE task_groups SET delivery='held' WHERE id=(SELECT group_id FROM tasks WHERE id='{task}');";
const DONE: &str = "UPDATE turns SET state='done',ended_at=20 WHERE thread_id='{child}';
    UPDATE tasks SET state='done',ended_at=20 WHERE id='{task}';";
const DELETED: &str = "DELETE FROM threads WHERE id='{child}';";
const INDEPENDENT: &str = "INSERT INTO promotions (child_thread,child_turn,folder_id,parent_thread,parent_turn,group_id,task_id,instance,
        model,effort,cwd,access,limited_to)
    SELECT '{child}',1,'folder','parent',1,group_id,id,instance,model,effort,cwd,access,limited_to FROM tasks WHERE id='{task}';";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Met,
    Pending,
    Lost,
}

#[test]
fn what_became_of_both_prerequisites_decides_whether_a_task_starts_waits_or_ends() {
    use Standing::{Lost, Met, Pending};
    let kinds: [(&[&str], Standing); 21] = [
        (&[], Pending),
        (
            &["UPDATE tasks SET state='starting',child_thread=NULL,child_turn=NULL WHERE id='{task}'"],
            Pending,
        ),
        (&[DONE], Met),
        (&[DONE, DELETED], Met),
        (&[DONE, INDEPENDENT], Met),
        (&["UPDATE tasks SET state='failed',ended_at=20 WHERE id='{task}'"], Lost),
        (
            &["UPDATE tasks SET state='stopped',ended_at=20 WHERE id='{task}'"],
            Lost,
        ),
        (
            &["UPDATE tasks SET state='refused',ended_at=20,child_thread=NULL,child_turn=NULL WHERE id='{task}'"],
            Lost,
        ),
        (&[INTERRUPTED], Pending),
        (
            &[INTERRUPTED, "UPDATE tasks SET limited_to='parent' WHERE id='{task}'"],
            Lost,
        ),
        (
            &[INTERRUPTED, "UPDATE tasks SET stop_scope='thread' WHERE id='{task}'"],
            Lost,
        ),
        (
            &[INTERRUPTED, "UPDATE turns SET state='done' WHERE thread_id='{child}'"],
            Lost,
        ),
        (
            &[INTERRUPTED, "UPDATE turns SET origin=NULL WHERE thread_id='{child}'"],
            Lost,
        ),
        (
            &[INTERRUPTED, "UPDATE turns SET mode='auto' WHERE thread_id='{child}'"],
            Lost,
        ),
        (&[INTERRUPTED, "UPDATE threads SET archived=1 WHERE id='{child}'"], Lost),
        (
            &[INTERRUPTED, "UPDATE threads SET waits_stopped=1 WHERE id='{child}'"],
            Lost,
        ),
        (
            &[
                INTERRUPTED,
                "INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at) VALUES ('{child}',2,'','','done',21)",
            ],
            Lost,
        ),
        (
            &[
                INTERRUPTED,
                "INSERT INTO steers (thread_id,seq,turn_number,text,at,created_at) VALUES ('{child}',1,1,'Go on',0,20)",
            ],
            Lost,
        ),
        (&[INTERRUPTED, DELETED], Lost),
        (&[INTERRUPTED, INDEPENDENT], Lost),
        (
            &[INTERRUPTED, "UPDATE threads SET title='Same' WHERE id='{child}'"],
            Pending,
        ),
    ];
    let store = store_for("standing");
    let mut parents = 0;
    for (first, one) in kinds {
        for (second, other) in kinds {
            parents += 1;
            let parent = format!("parent-{parents}");
            begin_thread(&store, &parent, "Plan");
            let request = request(
                &parent,
                &format!("key-{parents}"),
                &TaskReport::Each,
                &[&[], &[], &[1, 2]],
            );
            let tasks = give(&store, &request, LIMITED).unwrap().1;
            for (task, changes) in tasks.iter().zip([first, second]) {
                let child = &task.child.as_ref().unwrap().thread;
                for change in changes {
                    let change = change.replace("{child}", child).replace("{task}", &task.id);
                    store.conn.execute_batch(&change).unwrap();
                }
            }
            let what = format!("{first:?} {second:?}");
            let now = store.group_tasks(&parent, &tasks[0].group).unwrap();
            for (task, standing) in now.iter().zip([one, other]) {
                if task.state == TaskState::Interrupted {
                    assert_eq!(RecoveryAction::for_task(task).is_some(), standing == Pending, "{what}");
                }
            }
            let lost = one == Lost || other == Lost;
            let due = store.due_task(&tasks[2].id).unwrap().is_some();
            assert_eq!(due, one == Met && other == Met, "{what}");
            let ended = store.end_held_out(30).unwrap();
            assert_eq!(ended.len(), usize::from(lost), "{what}");
            let after = store.group_tasks(&parent, &tasks[0].group).unwrap();
            assert_eq!(after[2].waits_to_start(), !lost, "{what}");
            assert_eq!(after[2].never_started(), lost, "{what}");
            assert_eq!(after[..2], now[..2], "{what}");
        }
    }
    discard(store);
}

fn needs(orders: &[&[u32]], task: usize, other: usize) -> bool {
    orders[task].iter().any(|position| {
        let before = *position as usize - 1;
        before == other || needs(orders, before, other)
    })
}

fn run_all(store: &Store, parent: &str, group: &str, only: impl Fn(usize) -> bool) -> usize {
    let mut returned = 0;
    loop {
        for due in store.due_tasks().unwrap() {
            if only(due.task.position as usize) {
                let plan = started(&format!("late-{}", due.task.id), PARENT);
                store
                    .begin_waiting(&due.task.id, &plan, 25, PROJECT_LIMIT)
                    .unwrap()
                    .unwrap();
            }
        }
        let tasks = store.group_tasks(parent, group).unwrap();
        let working: Vec<_> = tasks
            .iter()
            .filter(|task| task.state == TaskState::Working && only(task.position as usize))
            .collect();
        if working.is_empty() {
            return returned;
        }
        for task in working {
            let ended = end(store, task, &TurnState::Done, 26).unwrap();
            returned += usize::from(ended.ready.is_some());
        }
    }
}

#[test]
fn a_task_that_did_not_succeed_ends_all_that_come_after_it_and_nothing_else() {
    let store = store_for("lost");
    let mut cases = 0;
    let second: [&[u32]; 2] = [&[], &[1]];
    let third: [&[u32]; 4] = [&[], &[1], &[2], &[1, 2]];
    for orders in second
        .iter()
        .flat_map(|two| third.iter().map(move |three| [&[][..], *two, *three]))
    {
        for lost in 0..3 {
            for (how, said) in [
                ("failed", "which failed."),
                ("stopped", "which was stopped."),
                ("interrupted", "which was interrupted and can’t be resumed."),
                ("cancelled", "which was stopped."),
                ("never", "which didn’t start."),
            ] {
                if orders[lost].is_empty() && matches!(how, "cancelled" | "never") {
                    continue;
                }
                let what = format!("{orders:?} {} {how}", lost + 1);
                cases += 1;
                let parent = format!("parent-{cases}");
                begin_thread(&store, &parent, "Plan");
                let request = request(&parent, &format!("key-{cases}"), &TaskReport::Group, &orders);
                let (receipt, tasks) = give(&store, &request, PARENT).unwrap();
                let group = receipt.group.as_str();
                run_all(&store, &parent, group, |task| needs(&orders, lost, task));
                let id = tasks[lost].id.as_str();
                let mut ended = match how {
                    "cancelled" => store.cancel_waiting(id, 27).unwrap(),
                    "never" => store.not_started(id, "Not here.", 27).unwrap(),
                    _ => {
                        if !orders[lost].is_empty() {
                            let plan = started(&format!("late-{id}"), PARENT);
                            store.begin_waiting(id, &plan, 27, PROJECT_LIMIT).unwrap().unwrap();
                        }
                        let task = &store.group_tasks(&parent, group).unwrap()[lost];
                        if how == "stopped" {
                            store.cancel_task(task.child.as_ref().unwrap()).unwrap();
                        }
                        let state = if how == "interrupted" {
                            TurnState::Interrupted
                        } else {
                            TurnState::Failed
                        };
                        end(&store, task, &state, 28).into_iter().collect()
                    }
                };
                let before = store.group_tasks(&parent, group).unwrap();
                ended.extend(store.end_held_out(29).unwrap());
                let ids: BTreeSet<_> = ended.iter().map(|task| task.assignment.1.id.as_str()).collect();
                let dependents: BTreeSet<_> = (0..3)
                    .filter(|task| *task == lost || needs(&orders, *task, lost))
                    .map(|task| tasks[task].id.as_str())
                    .collect();
                assert_eq!(ids, dependents, "{what}");
                let after = store.group_tasks(&parent, group).unwrap();
                for (index, task) in after.iter().enumerate() {
                    if index == lost {
                        assert!(task.ended.is_some(), "{what}");
                    } else if needs(&orders, index, lost) {
                        assert!(task.never_started() && task.child.is_none(), "{what}");
                        let reason = task.error.as_deref().unwrap();
                        assert!(reason.starts_with("This task waited for “Step "), "{what} {reason}");
                        if orders[index].contains(&(lost as u32 + 1)) {
                            assert!(reason.ends_with(said), "{what} {reason}");
                        }
                    } else {
                        let same = |task: &TaskSummary| (task.state.clone(), task.ended, task.child.clone());
                        assert_eq!(same(task), same(&before[index]), "{what}");
                    }
                }
                let returned = run_all(&store, &parent, group, |_| true)
                    + ended.iter().filter(|task| task.ready.is_some()).count();
                assert_eq!(returned, usize::from(how != "interrupted"), "{what}");
                for (index, task) in store.group_tasks(&parent, group).unwrap().iter().enumerate() {
                    if index != lost && !needs(&orders, index, lost) {
                        assert_eq!(task.state, TaskState::Done, "{what}");
                    }
                }
            }
        }
    }
    discard(store);
}

const SHAPES: [&[&[u32]]; 8] = [
    &[&[]],
    &[&[], &[]],
    &[&[], &[1]],
    &[&[], &[], &[]],
    &[&[], &[], &[1]],
    &[&[], &[], &[1, 2]],
    &[&[], &[1], &[1]],
    &[&[], &[1], &[2]],
];

#[derive(Clone, Copy, Debug)]
enum Move {
    Give(usize),
    Ends(usize, bool),
    Interrupted(usize),
    Resume(usize),
}

struct Places {
    store: Store,
    now: i64,
}

impl Places {
    fn new() -> Self {
        let store = store_for("places");
        begin_thread(&store, "parent", "Plan");
        Self { store, now: 20 }
    }

    fn live(&self) -> Vec<TaskSummary> {
        let groups = "SELECT DISTINCT g.id FROM task_groups g JOIN tasks t ON t.group_id=g.id
            WHERE t.ended_at IS NULL ORDER BY g.seq";
        let mut query = self.store.conn.prepare_cached(groups).unwrap();
        let groups: Vec<String> = query
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        groups
            .iter()
            .flat_map(|group| self.store.group_tasks("parent", group).unwrap())
            .collect()
    }

    fn takes(&mut self, one: Move) {
        self.now += 1;
        let now = self.now;
        let live = self.live();
        match one {
            Move::Give(shape) => {
                let request = request("parent", &format!("key-{now}"), &TaskReport::Each, SHAPES[shape]);
                let active = live.iter().filter(|task| task.state.is_active()).count();
                let taken = give(&self.store, &request, LIMITED);
                assert_eq!(taken.is_ok(), active + SHAPES[shape].len() <= 3);
            }
            Move::Ends(index, well) => {
                let state = if well { TurnState::Done } else { TurnState::Failed };
                if let Some(task) = live.get(index) {
                    end(&self.store, task, &state, now);
                }
            }
            Move::Interrupted(index) => {
                if let Some(task) = live.get(index) {
                    end(&self.store, task, &TurnState::Interrupted, now);
                }
            }
            Move::Resume(index) => {
                let Some(action) = live.get(index).and_then(RecoveryAction::for_task) else {
                    return;
                };
                if live.iter().filter(|task| task.state.is_active()).count() == 3 {
                    return;
                }
                let group = self.store.group_tasks("parent", &live[index].group).unwrap();
                assert!(recover(&self.store, action.request("parent", &group), now));
            }
        }
        self.store.end_held_out(now).unwrap();
        for due in self.store.due_tasks().unwrap() {
            let plan = started(&format!("late-{}", due.task.id), LIMITED);
            self.store
                .begin_waiting(&due.task.id, &plan, now, PROJECT_LIMIT)
                .unwrap()
                .unwrap();
        }
        let live = self.live();
        let waiting = live.iter().filter(|task| task.waits_to_start()).count();
        let active = live.iter().filter(|task| task.state.is_active()).count();
        assert!(waiting <= 2 && active <= 3, "{waiting} of {active}");
        assert_eq!(self.store.active_delegates("parent").unwrap().len(), active);
    }

    fn state(&self) -> Vec<String> {
        let mut groups: Vec<_> = self
            .live()
            .chunk_by(|one, other| one.group == other.group)
            .map(|group| {
                let mut tasks: Vec<_> = group
                    .iter()
                    .filter_map(|task| match &task.state {
                        TaskState::Starting => {
                            let mut states: Vec<_> = task.after.iter().map(|before| before.state.as_str()).collect();
                            states.sort_unstable();
                            Some(format!("waits for {states:?}"))
                        }
                        TaskState::Working => Some("works".into()),
                        _ => RecoveryAction::for_task(task).map(|_| "can go on".into()),
                    })
                    .collect();
                tasks.sort();
                tasks.join(", ")
            })
            .collect();
        groups.sort();
        groups
    }
}

#[test]
fn waiting_tasks_never_take_every_place_of_their_parent() {
    let mut places = Places::new();
    let mut seen = HashSet::from([places.state()]);
    let mut ahead = vec![Saved::of(&places.store)];
    while let Some(saved) = ahead.pop() {
        saved.put_back(&places.store);
        let mut moves: Vec<_> = (0..SHAPES.len()).map(Move::Give).collect();
        for (index, task) in places.live().iter().enumerate() {
            if task.state == TaskState::Working {
                moves.extend([
                    Move::Ends(index, true),
                    Move::Ends(index, false),
                    Move::Interrupted(index),
                ]);
            } else if RecoveryAction::for_task(task).is_some() {
                moves.push(Move::Resume(index));
            }
        }
        for one in moves {
            saved.put_back(&places.store);
            places.takes(one);
            if seen.insert(places.state()) {
                ahead.push(Saved::of(&places.store));
            }
        }
    }
    discard(places.store);
    assert!(seen.len() > 20, "{}", seen.len());
}

#[test]
fn an_order_names_earlier_tasks_that_can_start_and_a_group_without_that_is_not_saved() {
    let store = store_for("refused");
    begin_thread(&store, "parent", "Plan");
    let refused = || DelegatePlan::Refused {
        access: LIMITED,
        system_copy: false,
        chosen_mode: None,
        reason: "Not here.".into(),
    };
    let waits = || DelegatePlan::Waits {
        access: LIMITED,
        mode: limited("any", LIMITED).mode(),
        tools: crate::store::DelegateTools::None,
        allowed: false,
        why: None,
        copy: None,
    };
    let one = |child: &str| limited(child, LIMITED);
    let cases: [(&[&[u32]], Vec<DelegatePlan>); 7] = [
        (&[&[], &[2]], vec![one("a"), waits()]),
        (&[&[], &[3]], vec![one("a"), waits()]),
        (&[&[], &[0]], vec![one("a"), waits()]),
        (&[&[], &[]], vec![one("a"), waits()]),
        (&[&[], &[], &[1, 2]], vec![one("a"), refused(), waits()]),
        (&[&[1]], vec![waits()]),
        (&[&[], &[1]], vec![one("a"), one("b")]),
    ];
    for (orders, plans) in cases {
        let request = request("parent", "work", &TaskReport::Each, orders);
        let taken = store.begin_group(&request, &folder(), &plans, admission(true, 12));
        assert!(taken.is_err(), "{orders:?}");
    }
    let left = "SELECT (SELECT count(*) FROM task_groups),(SELECT count(*) FROM tasks),
        (SELECT count(*) FROM waiting_tasks),(SELECT count(*) FROM threads)";
    assert_eq!(text(&store, left), "Integer(0) Integer(0) Integer(0) Integer(1) \n");
    let request = request("parent", "work", &TaskReport::Each, &[&[], &[], &[1, 1]]);
    let plans = [one("a"), refused(), waits()];
    let (_, tasks) = store
        .begin_group(&request, &folder(), &plans, admission(true, 12))
        .unwrap();
    assert_eq!(tasks[2].after.len(), 1);
    discard(store);
}

#[test]
fn the_receipt_says_what_became_of_a_waiting_task_each_time_it_is_asked_for() {
    for outcome in ["starts", "stopped", "never"] {
        let store = store_for("receipt");
        begin_thread(&store, "parent", "Plan");
        let request = request("parent", "work", &TaskReport::Each, &[&[], &[1]]);
        let (receipt, tasks) = give(&store, &request, PARENT).unwrap();
        let second = || {
            let (receipt, same) = store.prior_group(&request).unwrap().unwrap();
            assert!(same);
            receipt.tasks[1].outcome.clone()
        };
        let DelegateOutcome::Waits {
            after, access, mode, ..
        } = &receipt.tasks[1].outcome
        else {
            panic!("{receipt:?}");
        };
        assert_eq!(after, std::slice::from_ref(&tasks[0].id));
        assert_eq!((*access, mode.as_str()), (PARENT, "full-access"));
        assert_eq!(second(), receipt.tasks[1].outcome);
        let running = store.tasks_still_running("parent", None).unwrap();
        assert_eq!((running.working, running.waiting), (1, 1));
        let refusal = match outcome {
            "starts" => {
                end(&store, &tasks[0], &TurnState::Done, 20).unwrap();
                let plan = started("late", PARENT);
                store
                    .begin_waiting(&tasks[1].id, &plan, 21, PROJECT_LIMIT)
                    .unwrap()
                    .unwrap();
                assert!(matches!(second(), DelegateOutcome::Started { child, .. } if child == "late"));
                let running = store.tasks_still_running("parent", None).unwrap();
                assert_eq!((running.working, running.waiting), (1, 0));
                discard(store);
                continue;
            }
            "stopped" => {
                store.stop_tasks(Some("parent"), Some(1), Some(1)).unwrap();
                "This task was stopped before it started."
            }
            _ => {
                store.not_started(&tasks[1].id, "The folder changed.", 20).unwrap();
                "The folder changed."
            }
        };
        assert!(matches!(second(), DelegateOutcome::Refused { refusal: said } if said == refusal));
        let page = TaskResultPage {
            task: tasks[1].id.clone(),
            offset: 0,
        };
        let result = store.task_result("parent", &page, &[]).unwrap().unwrap();
        assert_eq!((result.prompt_sent, result.answer), (Some(false), None));
        discard(store);
    }
}

#[test]
fn a_task_starts_with_the_brief_and_the_access_that_were_approved_or_not_at_all() {
    let store = store_for("start");
    let path = store.path().to_owned();
    begin_thread(&store, "parent", "Plan");
    let mut request = request("parent", "work", &TaskReport::Each, &[&[], &[1]]);
    let choice = &mut request.assignments[1];
    choice.brief = "Write the summary.".into();
    choice.context = Some("Only this.".into());
    choice.done_when = Some("Name a line.".into());
    choice.files = vec!["summary.md".into()];
    let message = request.prompt(&request.assignments[1]).into_owned();
    let (_, tasks) = give(&store, &request, PARENT).unwrap();
    end(&store, &tasks[0], &TurnState::Done, 20).unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 30).unwrap();
    let id = tasks[1].id.as_str();
    let waiting = store.due_task(id).unwrap().unwrap();
    assert_eq!((waiting.parent.as_str(), waiting.allowed), ("parent", true));
    assert_eq!(
        (waiting.folder.cwd.as_str(), waiting.folder.identity.as_str()),
        ("/tmp", "folder")
    );
    assert_eq!(waiting.assignment, request.assignments[1]);
    assert_eq!(waiting.prompt(), message);
    for other in [
        ordinary("late", "auto"),
        limited("late", LIMITED),
        DelegatePlan::Waits {
            access: PARENT,
            mode: "full-access".into(),
            tools: crate::store::DelegateTools::None,
            allowed: true,
            why: None,
            copy: None,
        },
    ] {
        assert!(store.begin_waiting(id, &other, 31, PROJECT_LIMIT).is_err());
        assert!(store.thread_meta("late").unwrap().is_none());
        assert!(store.due_task(id).unwrap().is_some());
    }
    store
        .conn
        .execute("UPDATE threads SET waits_stopped=1 WHERE id='parent'", [])
        .unwrap();
    assert!(
        store
            .begin_waiting(id, &started("late", PARENT), 32, PROJECT_LIMIT)
            .unwrap()
            .is_none()
    );
    store
        .conn
        .execute(
            "UPDATE threads SET waits_stopped=0,baseline='workspace-write',baseline_instance=?1 WHERE id='parent'",
            [&waiting.assignment.instance],
        )
        .unwrap();
    let (parent, task) = store
        .begin_waiting(id, &started("late", PARENT), 33, PROJECT_LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!((parent.as_str(), task.id.as_str(), task.started), ("parent", id, 33));
    assert_eq!((task.at, task.seq, task.position), (tasks[1].at, tasks[1].seq, 1));
    assert_eq!((tasks[1].why.as_deref(), task.why.as_deref()), (Some(LESS), Some(LESS)));
    assert_eq!(
        store.saved_access("late").unwrap(),
        SavedAccess::begun(Some("workspace-write"))
    );
    let turn = &store.get_thread("late").unwrap().unwrap().turns[0];
    assert_eq!(turn.message, message);
    let saved = "SELECT done_when,assignment_start,mode,(SELECT files FROM tasks WHERE child_thread='late')
        FROM turns WHERE thread_id='late'";
    let expected = "Text([78, 97, 109, 101, 32, 97, 32, 108, 105, 110, 101, 46])";
    let saved = text(&store, saved);
    assert!(saved.starts_with(expected), "{saved}");
    let files: String = store
        .conn
        .query_row("SELECT files FROM tasks WHERE id=?1", [id], |row| row.get(0))
        .unwrap();
    assert_eq!(files, r#"["/tmp/summary.md"]"#);
    assert!(
        store
            .begin_waiting(id, &started("late", PARENT), 34, PROJECT_LIMIT)
            .unwrap()
            .is_none()
    );
    discard(store);
}

#[test]
fn a_waiting_task_keeps_its_place_and_its_group_while_other_children_are_independent() {
    let store = store_for("independent");
    for parent in ["parent", "other"] {
        begin_thread(&store, parent, "Plan");
    }
    let elsewhere = give(&store, &request("other", "far", &TaskReport::Each, &[&[]]), LIMITED)
        .unwrap()
        .1;
    assert!(!store.promote("far-1", &elsewhere[0].id).unwrap().is_empty());
    let request_for = |key: &str, orders: &[&[u32]]| request("parent", key, &TaskReport::Each, orders);
    let (_, tasks) = give(&store, &request_for("work", &[&[], &[1]]), LIMITED).unwrap();
    end(&store, &tasks[0], &TurnState::Interrupted, 20).unwrap();
    assert_eq!(store.active_delegates("parent").unwrap().len(), 1);
    let shown = store.task_progress("parent", "/tmp").unwrap();
    assert_eq!(shown.len(), 2);
    assert!(shown[1].result.task.waits_to_start());
    assert!(give(&store, &request_for("more", &[&[], &[], &[]]), LIMITED).is_err());
    assert!(give(&store, &request_for("less", &[&[], &[]]), LIMITED).is_ok());
    discard(store);
}

#[test]
fn a_task_that_no_longer_waits_is_not_announced_again_with_what_its_start_needed() {
    let store = store_for("start-needs");
    begin_thread(&store, "parent", "Check");
    let request = request("parent", "group", &TaskReport::Each, &[&[], &[1], &[1]]);
    let (_, tasks) = give(&store, &request, LIMITED).unwrap();
    let [_, ended, waits] = tasks.as_slice() else {
        unreachable!()
    };
    let needs = |tasks: &[&TaskSummary]| {
        let needs = tasks.iter().map(|task| (task.id.clone(), StartNeed::Message)).collect();
        store.set_start_needs(&needs).unwrap();
        let changed = store.take_changed_waits().unwrap();
        changed.into_iter().map(|(_, task)| task.id).collect::<BTreeSet<_>>()
    };
    let start = |task: &TaskSummary| DecisionLink {
        thread: "parent".into(),
        turn: 1,
        target: DecisionTarget::Start {
            group: task.group.clone(),
            task: task.id.clone(),
            need: StartNeed::Message,
        },
    };
    assert_eq!(needs(&[ended, waits]), [ended.id.clone(), waits.id.clone()].into());
    assert_eq!(
        store.task_decision_links("parent").unwrap(),
        [start(ended), start(waits)]
    );
    store.cancel_waiting(&ended.id, 20).unwrap();
    let over = store.take_changed_waits().unwrap();
    assert_eq!(over.iter().map(|(_, task)| &task.id).collect::<Vec<_>>(), [&ended.id]);
    assert!(needs(&[waits]).is_empty());
    assert_eq!(store.task_decision_links("parent").unwrap(), [start(waits)]);
    assert_eq!(needs(&[]), [waits.id.clone()].into());
    assert!(store.task_decision_links("parent").unwrap().is_empty());
    discard(store);
}

#[test]
fn the_next_task_gets_the_answers_in_order_cut_at_a_whole_character_and_knows_which_are_gone() {
    let store = store_for("answers");
    begin_thread(&store, "parent", "Plan");
    let request = request("parent", "work", &TaskReport::Each, &[&[], &[], &[2, 1]]);
    let (_, tasks) = give(&store, &request, LIMITED).unwrap();
    let long = format!("a{}", "é".repeat(10_000));
    store.append_answer("work-1", 1, &long, 13).unwrap();
    store.append_answer("work-2", 1, "Two are missing.", 13).unwrap();
    for task in &tasks[..2] {
        end(&store, task, &TurnState::Done, 20).unwrap();
    }
    let started = started("late", LIMITED);
    store
        .begin_waiting(&tasks[2].id, &started, 21, PROJECT_LIMIT)
        .unwrap()
        .unwrap();
    let results = store.prerequisite_results(&tasks[2].id, &[]).unwrap();
    let ids: Vec<_> = results.iter().map(|result| result.task.id.as_str()).collect();
    assert_eq!(ids, [tasks[0].id.as_str(), tasks[1].id.as_str()]);
    let first = results[0].answer.as_deref().unwrap();
    assert!(results[0].truncated && long.starts_with(first));
    assert_eq!(first.len(), 16 * 1024 - 1);
    assert_eq!(
        (results[1].answer.as_deref(), results[1].truncated),
        (Some("Two are missing."), false)
    );
    store.delete_thread("work-2", 22).unwrap();
    let results = store.prerequisite_results(&tasks[2].id, &[]).unwrap();
    assert_eq!((&results[1].answer, results[1].truncated), (&None, false));
    discard(store);
}

#[test]
fn machine_activity_queued_deadlines_have_a_separate_database_and_omission_stays_absent() {
    let store = store_for("assigned-time");
    begin_thread(&store, "parent", "Plan");
    store.finish_turn("parent", 1, &TurnState::Done, None, 11).unwrap();
    let mut work = request("parent", "step", &TaskReport::Each, &[&[], &[1], &[1]]);
    let deadline = "2030-06-01T18:00:00Z";
    work.assignments[1].deadline = Some(deadline.into());
    let (_, tasks) = give(&store, &work, LIMITED).unwrap();
    for (task, expected) in tasks.iter().skip(1).zip([Some(deadline), None]) {
        let saved: String = store
            .conn
            .query_row("SELECT assignment FROM waiting_tasks WHERE task=?1", [&task.id], |r| {
                r.get(0)
            })
            .unwrap();
        let data: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(data.get("deadline"), expected.map(serde_json::Value::from).as_ref());
        let deadline: Option<String> = store
            .conn
            .query_row(
                "SELECT (SELECT value FROM meta WHERE key='task_deadline:'||?1)",
                [&task.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(deadline.as_deref(), expected);
    }
    let state = Path::new("/state");
    for earlier in [74, 75, 76, 77, 78] {
        assert_ne!(
            database_in(state),
            state.join(schema::file_name(earlier, schema::SCHEMA))
        );
    }
}

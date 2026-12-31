use super::TurnTracker;
use crowbar_protocol::lever::{
    StartNeed, TaskChanges, TaskDelegates, TaskOverlap, TaskPause, TaskRecovery, TaskSummary,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(PartialEq, Eq)]
struct ToldRow {
    turn: Option<u64>,
    waiting: bool,
    pause: Option<TaskPause>,
    delegates: Option<TaskDelegates>,
    paired_stop: bool,
    independent: bool,
    return_pending: bool,
    group_stopped: bool,
    group_work_pending: bool,
    recovery: Option<TaskRecovery>,
    needs: Option<StartNeed>,
}

impl ToldRow {
    fn of(task: &TaskSummary) -> Self {
        Self {
            turn: task.child.as_ref().map(|child| child.turn),
            waiting: task.waiting,
            pause: task.pause,
            delegates: task.delegates.clone(),
            paired_stop: task
                .fleet
                .as_deref()
                .and_then(crowbar_protocol::lever::FleetTaskView::status)
                == Some(crowbar_protocol::lever::FleetTaskState::Stopping),
            independent: task.independent,
            return_pending: task.return_pending,
            group_stopped: task.group_stopped,
            group_work_pending: task.group_work_pending,
            recovery: task.recovery,
            needs: task.needs.clone(),
        }
    }
}

type ToldFiles = (Option<Box<TaskChanges>>, Vec<TaskOverlap>);
type WaitingShares = BTreeSet<(String, u64, Option<String>)>;

#[derive(Default)]
pub(in crate::service) struct RowCheck {
    pub(in crate::service) include_inputs: bool,
    pub(in crate::service) ask_changed: bool,
}

#[derive(Default)]
pub(super) struct RowsTold {
    open: HashMap<String, ToldRow>,
    files: HashMap<String, ToldFiles>,
    to_check: BTreeMap<String, RowCheck>,
    goal_work: BTreeSet<(String, Option<u64>)>,
    shares: WaitingShares,
}

impl TurnTracker {
    pub(in crate::service) fn goal_work_changed(&mut self, thread: &str, turn: u64) {
        self.rows.goal_work.insert((thread.to_owned(), Some(turn)));
    }

    pub(in crate::service) fn desktop_stop_changed(&mut self, thread: &str) {
        self.rows.goal_work.insert((thread.to_owned(), None));
    }

    pub(in crate::service) fn take_goal_work_changes(&mut self) -> BTreeSet<(String, Option<u64>)> {
        std::mem::take(&mut self.rows.goal_work)
    }

    pub(in crate::service) fn check_row_of(&mut self, child: &str) {
        self.rows.to_check.entry(child.to_owned()).or_default();
    }

    pub(in crate::service) fn check_input_rows(&mut self, child: &str) {
        self.rows.to_check.entry(child.to_owned()).or_default().include_inputs = true;
    }

    pub(in crate::service) fn desktop_activity_changed(&mut self, thread: &str, turn: u64, ask_changed: bool) {
        self.goal_work_changed(thread, turn);
        let check = self.rows.to_check.entry(thread.to_owned()).or_default();
        check.include_inputs = true;
        check.ask_changed |= ask_changed;
    }

    pub(in crate::service) fn changed_shares(&self) -> Option<WaitingShares> {
        let waiting = self.shares.waiting_shares().filter(|share| !share.resolving);
        let now = waiting
            .map(|share| (share.thread_id.clone(), share.turn, share.subagent_id.clone()))
            .collect();
        (now != self.rows.shares).then_some(now)
    }

    pub(in crate::service) fn shares_told(&mut self, now: WaitingShares) {
        let changed = now.symmetric_difference(&self.rows.shares);
        for (thread, ..) in changed {
            self.rows.to_check.entry(thread.clone()).or_default().include_inputs = true;
        }
        self.rows.shares = now;
    }

    pub(in crate::service) fn next_row_to_check(&mut self) -> Option<(String, RowCheck)> {
        self.rows.to_check.pop_first()
    }

    pub(in crate::service) fn row_told(&mut self, parent: &str, task: &TaskSummary) {
        let files = (task.changes.clone(), task.overlaps.clone());
        self.rows.files.insert(task.id.clone(), files);
        let changed = if task.ended.is_some() {
            self.rows.open.remove(&task.id);
            if self.rows.open.is_empty() {
                self.rows.files.clear();
            }
            true
        } else {
            let row = ToldRow::of(task);
            let same = self.rows.open.get(&task.id) == Some(&row);
            self.rows.open.insert(task.id.clone(), row);
            !same
        };
        if changed {
            if (task.ended.is_some() || task.independent || task.group_stopped) && self.has_open_task(parent) {
                self.check_input_rows(parent);
            } else {
                self.check_row_of(parent);
            }
        }
    }

    pub(in crate::service) fn told_files(&self, task: &TaskSummary) -> bool {
        let told = self.rows.files.get(&task.id);
        told.is_some_and(|(changes, overlaps)| *changes == task.changes && *overlaps == task.overlaps)
    }

    pub(in crate::service) fn told_row(&self, task: &TaskSummary) -> bool {
        self.rows.open.get(&task.id) == Some(&ToldRow::of(task))
    }
}

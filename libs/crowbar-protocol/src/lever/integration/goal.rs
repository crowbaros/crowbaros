use super::{IntegrationReceipt, IntegrationState, ProjectScriptStatus};
use crate::lever::{GoalState, GoalStatus, GoalTask, GoalWork, ProjectScriptRun, TaskState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub const GOAL_INTEGRATION_LIMITS: &str = "A check covers only the named command. It doesn’t finish the goal or authorize a push, pull request, merge, publication or deletion.";

/// The goal revision chosen for application and the current instructions in its conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationGoal {
    pub thread: String,
    pub goal: String,
    pub revision: u64,
    pub current_revision: u64,
    pub state: GoalState,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_when: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_when: Option<String>,
}

impl IntegrationGoal {
    pub fn work(&self) -> GoalWork {
        GoalWork {
            goal: self.goal.clone(),
            expected_revision: self.current_revision,
        }
    }

    pub fn label(&self) -> String {
        let mut label = format!(
            "Goal {} · Revision {} · {}",
            self.goal,
            self.current_revision,
            self.state.label()
        );
        if self.revision != self.current_revision {
            let _ = write!(label, " · Selected for revision {}", self.revision);
        }
        label
    }
}

fn proposals(tasks: &[GoalTask]) -> BTreeMap<&str, &GoalTask> {
    let mut latest = BTreeMap::new();
    for task in tasks {
        if let Some(copy) = task.copy.as_deref()
            && !task.state.is_active()
            && task.state != TaskState::Refused
            && (task.state != TaskState::Done || task.changed_files != Some(0))
        {
            let newest = latest.entry(copy).or_insert(task);
            if task.child.as_ref().map(|c| c.turn) > newest.child.as_ref().map(|c| c.turn) {
                *newest = task;
            }
        }
    }
    latest
}

impl GoalStatus {
    pub fn proposed_copies(&self) -> BTreeSet<&str> {
        proposals(&self.tasks).into_keys().collect()
    }
}

impl IntegrationReceipt {
    fn includes_edits(&self, copy: &str, task: &GoalTask, tasks: &[GoalTask]) -> bool {
        let Some(selected) = self.fully_selected_tasks.get(copy) else {
            return false;
        };
        let here = !self.state.resolved()
            && self
                .sources
                .iter()
                .any(|source| source.copy == copy && source.task.as_ref() == Some(selected));
        let elsewhere = self.other_applications.get(copy).is_some_and(|state| !state.resolved())
            && self.other_application_tasks.get(copy) == Some(selected);
        (here || elsewhere)
            && (selected == &task.id
                && (task.changed_files.is_some()
                    || task.latest_turn_id.is_none_or(|latest| {
                        self.turn_watermarks
                            .get(copy)
                            .is_some_and(|watermark| latest <= *watermark)
                    }))
                || tasks.iter().any(|later| {
                    later.id == *selected
                        && later.copy.as_deref() == Some(copy)
                        && later.changed_files == Some(0)
                        && later.state == TaskState::Done
                        && later
                            .child
                            .as_ref()
                            .zip(task.child.as_ref())
                            .is_some_and(|(new, old)| new.thread == old.thread && new.turn > old.turn)
                }))
    }

    pub fn proposed_copies<'a>(&self, tasks: &'a [GoalTask]) -> BTreeSet<&'a str> {
        proposals(tasks)
            .into_iter()
            .filter_map(|(copy, task)| (!self.includes_edits(copy, task, tasks)).then_some(copy))
            .collect()
    }

    pub fn other_copy_labels(&self, tasks: &[GoalTask]) -> Vec<String> {
        self.other_applications
            .iter()
            .filter(|(copy, _)| tasks.iter().any(|task| task.copy.as_ref() == Some(copy)))
            .filter_map(|(copy, state)| match state {
                IntegrationState::Applied => Some(format!("Applied in another selection · copy {copy}")),
                IntegrationState::Interrupted => Some(format!("Interrupted selection · copy {copy}")),
                _ => None,
            })
            .chain(
                self.more_applications
                    .then(|| "Check project history for earlier selections.".into()),
            )
            .collect()
    }

    pub fn checked_run(&self, run: &ProjectScriptRun, revision: &str) -> bool {
        self.project == run.project
            && self.destination.path == run.cwd
            && !run.setup
            && run.status.finished()
            && self.check.as_ref().is_some_and(|check| {
                check.run == run.run_id
                    && check.script == run.script_id
                    && check.revision == revision
                    && check.status == run.status
                    && check.exit_code == run.exit_code
            })
    }

    pub fn verified(&self, current: bool, check_current: bool) -> bool {
        self.state == IntegrationState::Applied
            && current
            && check_current
            && self.goal.as_ref().is_some_and(|goal| {
                goal.state == GoalState::Open
                    && self.check.as_ref().is_some_and(|check| {
                        check.goal_revision == Some(goal.current_revision)
                            && check.status == ProjectScriptStatus::Succeeded
                            && check.exit_code == Some(0)
                            && check.files.is_some()
                            && !check.changed
                    })
            })
    }

    pub fn destination_outcome(&self, current: bool, check_current: bool) -> &'static str {
        if self.state != IntegrationState::Applied || self.goal.is_none() {
            return self.outcome();
        }
        if !current {
            return "Applied · destination changed. Review the files before continuing.";
        }
        if self.verified(current, check_current) {
            return "Verified in project";
        }
        if let (Some(goal), Some(check)) = (&self.goal, &self.check) {
            if goal.state != GoalState::Open || check.goal_revision != Some(goal.current_revision) {
                return "Applied · the saved check doesn’t verify this goal revision.";
            }
            if check.status == ProjectScriptStatus::Succeeded && check.files.is_some() && !check.changed {
                return "Applied · check the current project files and command again.";
            }
        }
        self.outcome()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn goal_integration_a_copy_is_proposed_until_a_selection_covers_its_latest_task() {
        use IntegrationState::{Applied, Interrupted, Recovered, Unchanged};
        let mut tasks: Vec<GoalTask> = serde_json::from_value(json!([
            {"id":"k-first","group":"first","thread":"t-book","turn":1,"copy":"c-page","state":"done",
                "child":{"thread":"t-copy","turn":1},"changed_files":1},
            {"id":"k-next","group":"next","thread":"t-book","turn":1,"copy":"c-page","state":"done",
                "child":{"thread":"t-copy","turn":2},"changed_files":1}
        ]))
        .unwrap();
        let mut receipt: IntegrationReceipt = serde_json::from_value(json!({
            "point":"i-one","project":"book","state":"applied","at":1,"destination_revision":"selected",
            "destination":{"path":"/book","identity":"original"},"written":["page"],"left":[],"other_acts":0,
            "sources":[{"copy":"c-page","folder":{"path":"/copies/page","identity":"copy"},
                "start":"initial","task":"k-first","revision":"saved"}],"selected":[]
        }))
        .unwrap();
        let states = [Applied, Interrupted, Recovered, Unchanged];
        let selections = || {
            states
                .into_iter()
                .flat_map(|state| ["k-first", "k-next"].map(|task| (state, task)))
        };
        let covers = |(state, task)| matches!(state, Applied | Interrupted) && task == "k-next";
        for here in selections() {
            for other in selections() {
                receipt.state = here.0;
                receipt.sources[0].task = Some(here.1.into());
                receipt.other_applications.insert("c-page".into(), other.0);
                receipt.other_application_tasks.insert("c-page".into(), other.1.into());
                receipt.fully_selected_tasks.insert("c-page".into(), "k-next".into());
                let expected = if covers(here) || covers(other) {
                    BTreeSet::new()
                } else {
                    BTreeSet::from(["c-page"])
                };
                for order in [0, 1] {
                    assert_eq!(receipt.proposed_copies(&tasks), expected, "{here:?} {other:?} {order}");
                    tasks.reverse();
                }
            }
        }
    }

    #[test]
    fn goal_integration_an_earlier_selection_without_an_assignment_never_covers_new_work() {
        let tasks: Vec<GoalTask> = serde_json::from_value(json!([
            {"id":"k-next","group":"again","thread":"t-book","turn":2,"state":"done","copy":"c-map",
                "child":{"thread":"t-copy","turn":2},"changed_files":1}
        ]))
        .unwrap();
        let mut receipt: IntegrationReceipt = serde_json::from_value(json!({
            "point":"i-one","project":"book","state":"applied","at":1,"destination_revision":"selected",
            "destination":{"path":"/book","identity":"original"},"written":["page"],"left":[],"other_acts":0,
            "sources":[],"selected":[],"other_applications":{"c-map":"applied"}
        }))
        .unwrap();
        let proposed = BTreeSet::from(["c-map"]);
        assert_eq!(receipt.proposed_copies(&tasks), proposed);
        receipt.fully_selected_tasks.insert("c-map".into(), "k-next".into());
        assert_eq!(receipt.proposed_copies(&tasks), proposed);
        receipt.other_application_tasks.insert("c-map".into(), "k-first".into());
        assert_eq!(receipt.proposed_copies(&tasks), proposed);
        receipt.other_application_tasks.insert("c-map".into(), "k-next".into());
        assert!(receipt.proposed_copies(&tasks).is_empty());
        receipt.fully_selected_tasks.clear();
        assert_eq!(receipt.proposed_copies(&tasks), proposed);
    }

    #[test]
    fn goal_integration_only_finished_edits_are_proposals_and_a_later_empty_turn_cannot_erase_them() {
        let mut tasks: Vec<GoalTask> = serde_json::from_value(json!([
            {"id":"k-first","group":"one","thread":"t-book","turn":1,"state":"done","copy":"c-map",
                "child":{"thread":"t-copy","turn":1},"changed_files":1},
            {"id":"k-next","group":"again","thread":"t-book","turn":2,"state":"done","copy":"c-map",
                "child":{"thread":"t-copy","turn":2},"changed_files":0},
            {"id":"k-queued","group":"later","thread":"t-book","turn":2,"state":"starting","copy":"c-queued"},
            {"id":"k-active","group":"later","thread":"t-book","turn":2,"state":"working","copy":"c-active"}
        ]))
        .unwrap();
        let mut receipt: IntegrationReceipt = serde_json::from_value(json!({
            "point":"i-one","project":"book","state":"applied","at":1,"destination_revision":"selected",
            "destination":{"path":"/book","identity":"original"},"written":["page"],"left":[],"other_acts":0,
            "sources":[{"copy":"c-map","folder":{"path":"/copies/map","identity":"copy"},
                "start":"initial","task":"k-first","revision":"saved"}],"selected":[]
        }))
        .unwrap();
        let pending = BTreeSet::from(["c-map"]);
        assert_eq!(receipt.proposed_copies(&tasks), pending);
        receipt.fully_selected_tasks.insert("c-map".into(), "k-first".into());
        assert!(receipt.proposed_copies(&tasks).is_empty());
        tasks[1].changed_files = None;
        assert_eq!(receipt.proposed_copies(&tasks), pending);
        tasks[1].changed_files = Some(0);
        receipt.sources[0].task = Some("k-next".into());
        receipt.fully_selected_tasks.insert("c-map".into(), "k-next".into());
        tasks.reverse();
        assert!(receipt.proposed_copies(&tasks).is_empty());
    }

    #[test]
    fn goal_integration_a_receipt_watermark_covers_unknown_task_counts_only_until_later_work() {
        let tasks: Vec<GoalTask> = serde_json::from_value(json!([
            {"id":"k-work","group":"one","thread":"t-book","turn":1,"state":"done","copy":"c-map",
                "child":{"thread":"t-copy","turn":1},"latest_turn_id":12}
        ]))
        .unwrap();
        let mut receipt: IntegrationReceipt = serde_json::from_value(json!({
            "point":"i-one","project":"book","state":"applied","at":1,"destination_revision":"selected",
            "destination":{"path":"/book","identity":"original"},"written":["page"],"left":[],"other_acts":0,
            "sources":[{"copy":"c-map","folder":{"path":"/copies/map","identity":"copy"},
                "start":"initial","task":"k-work","revision":"saved"}],"selected":[],
            "fully_selected_tasks":{"c-map":"k-work"},"turn_watermarks":{"c-map":12}
        }))
        .unwrap();
        assert!(receipt.proposed_copies(&tasks).is_empty());
        receipt.turn_watermarks.insert("c-map".into(), 11);
        assert_eq!(receipt.proposed_copies(&tasks), BTreeSet::from(["c-map"]));
        receipt.turn_watermarks.clear();
        assert_eq!(receipt.proposed_copies(&tasks), BTreeSet::from(["c-map"]));
    }

    #[test]
    fn verification_requires_every_piece_of_evidence_from_the_latest_check() {
        let passed: IntegrationReceipt = serde_json::from_value(json!({
            "point":"i-one","project":"book","state":"applied","at":1,"destination_revision":"selected",
            "destination":{"path":"/book","identity":"original"},"written":["page"],"left":[],"other_acts":0,
            "sources":[],"selected":[],"goal":{"goal":"g-book","thread":"t-book","revision":1,
                "current_revision":2,"state":"open","text":"Check the page"},
            "check":{"run":"a-one","script":"proof","name":"Proof","revision":"action","goal_revision":2,
                "status":"succeeded","exit_code":0,"at":2,"changed":false,"files":"checked"}
        }))
        .unwrap();
        for missing in 0..2048 {
            let mut row = passed.clone();
            row.earlier_checks.push(passed.check.clone().unwrap());
            let current = missing & 1 == 0;
            let check_current = missing & 2 == 0;
            if missing & 4 != 0 {
                row.state = IntegrationState::Interrupted;
            }
            if missing & 8 != 0 {
                row.goal.as_mut().unwrap().state = GoalState::Stopped;
            }
            if missing & 16 != 0 {
                row.goal = None;
            }
            let check = row.check.as_mut().unwrap();
            if missing & 32 != 0 {
                check.goal_revision = Some(1);
            }
            if missing & 64 != 0 {
                check.status = ProjectScriptStatus::Failed;
            }
            if missing & 128 != 0 {
                check.exit_code = Some(1);
            }
            if missing & 256 != 0 {
                check.changed = true;
            }
            if missing & 512 != 0 {
                check.files = None;
            }
            if missing & 1024 != 0 {
                row.check = None;
            }
            assert_eq!(row.verified(current, check_current), missing == 0);
            assert_eq!(
                row.destination_outcome(current, check_current) == "Verified in project",
                missing == 0
            );
        }
        let mut old = serde_json::to_value(&passed).unwrap();
        old["check"].as_object_mut().unwrap().remove("goal_revision");
        let unbound: IntegrationReceipt = serde_json::from_value(old).unwrap();
        assert!(!unbound.verified(true, true));
    }
}

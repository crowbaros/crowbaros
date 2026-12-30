use crate::project::copies::{removal::Plan, version};
use crate::project::recovery::integration::{Source, VersionInput};
use crate::service::record::Recorded;
use crate::service::wire::unix_now;
use crowbar_protocol::lever::{
    ChosenVersion, IntegrationGoal, MAX_ACTIVE_DELEGATES, ProjectCopy, ProjectVersion, SelectedVersion, TaskState,
    TaskSummary, TurnState, VersionReview, VersionsRequest,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::Instant;

const UNAVAILABLE: &str = "Choose a group of alternatives in this thread.";
const CHANGED: &str = "The goal, versions or your choice changed. Compare the versions again.";
const CHOOSE: &str = "Compare versions and save your choice for the current goal before choosing changes.";
const NO_COPY: &str = "This thread no longer owns the copy. Check its location.";
const CHECK_FAILED: &str = "Lever couldn’t read the record of these versions. Try again.";

#[derive(PartialEq, Eq)]
pub(super) struct Review {
    goal: Option<Box<IntegrationGoal>>,
    versions: Vec<ProjectVersion>,
    copies: Vec<Option<ProjectCopy>>,
    paths: version::StartingPaths,
}

pub(super) struct Comparison {
    pub(super) request: VersionsRequest,
    plan: Review,
    revisions: Vec<Result<Option<String>, version::Unverified>>,
}

fn assignment(task: TaskSummary) -> Result<ProjectVersion, &'static str> {
    let copy = task.copy.ok_or(UNAVAILABLE)?;
    let copy = *copy;
    let copy_folder = copy.made.ok_or(UNAVAILABLE)?;
    let blocked = if copy_folder.copy_removed {
        Some("Copy removed. The thread keeps its record.")
    } else if task.independent {
        Some("This thread is independent. Its later work stays separate.")
    } else if task.child.is_none() || task.access.limited() {
        Some("This version no longer has an attached writable thread.")
    } else {
        None
    };
    Ok(ProjectVersion {
        task: task.id,
        name: task.purpose.unwrap_or_else(|| format!("Version {}", task.position + 1)),
        copy: copy_folder,
        alternative: *copy.alternative.ok_or(UNAVAILABLE)?,
        assigned: task.state,
        error: task.error,
        child: task.child,
        excerpt: task.excerpt,
        changes: task.changes,
        latest: None,
        revision: None,
        blocked: blocked.map(str::to_owned),
    })
}

fn owned_plan(
    parent: &str,
    row: &mut ProjectVersion,
    record: &Recorded<'_>,
    check_users: &impl Fn(&mut Plan),
) -> Result<Plan, &'static str> {
    let child = row.child.as_ref().ok_or(NO_COPY)?;
    if !record.delegate_available(parent, &child.thread) {
        return Err("This thread is archived or being deleted.");
    }
    let latest = record.version_turn(&child.thread).map_err(|_| CHECK_FAILED)?;
    if latest.turn < child.turn {
        return Err(CHECK_FAILED);
    }
    let continuation = if latest.turn > child.turn {
        record.task_for_child(&child.thread).map_err(|_| CHECK_FAILED)?
    } else {
        None
    };
    let unsuccessful_revision = continuation.as_ref().is_some_and(|(_, task)| {
        task.child.as_ref().is_some_and(|assigned| assigned.turn == latest.turn) && task.state != TaskState::Done
    });
    let revised = (latest.turn > child.turn && latest.outcome == TurnState::Done && !unsuccessful_revision)
        .then_some(latest.turn);
    let mut plan = record.version_plan(parent, &row.task, revised).map_err(|_| NO_COPY)?;
    check_users(&mut plan);
    let [owner] = plan.review.copies.as_slice() else {
        return Err(NO_COPY);
    };
    let copy = &owner.copy;
    if copy.id != row.copy.copy_id
        || copy.project != row.alternative.project
        || copy.working.identity != row.alternative.working_identity
        || copy.source.identity != row.alternative.source_identity
        || copy.working.path != row.copy.copy_path
        || copy.source.path != row.copy.copy_source
    {
        return Err(NO_COPY);
    }
    let running = latest.outcome == TurnState::Working
        || row.assigned.is_active()
        || continuation.as_ref().is_some_and(|(_, task)| task.state.is_active());
    row.latest = Some(latest);
    if !running && (!row.successful() || unsuccessful_revision) {
        return Err(
            "This version needs a successful result. Ask for another pass in the child thread before choosing it.",
        );
    }
    if running || owner.blocked.is_some() {
        return Err("This copy is in use. Finish or stop the work before choosing it.");
    }
    Ok(plan)
}

impl Review {
    fn bind(&self, group: &str, sources: &mut [&mut Source]) -> Result<(), &'static str> {
        for (row, copy) in self.versions.iter().zip(&self.copies) {
            let source = sources.iter_mut().find(|source| source.copy.id == row.copy.copy_id);
            let Some(chosen) = &row.alternative.chosen else {
                if source.is_some() {
                    return Err(CHOOSE);
                }
                continue;
            };
            let source = source.ok_or(CHOOSE)?;
            if copy.as_ref() != Some(&source.copy)
                || row.child.as_ref().map(|child| &child.thread) != source.thread.as_ref()
                || !row.successful()
                || row
                    .latest
                    .as_ref()
                    .is_none_or(|turn| turn.turn != chosen.turn || turn.outcome != chosen.outcome)
                || self.goal.as_ref().map(|goal| goal.current_revision) != chosen.goal_revision
            {
                return Err(CHANGED);
            }
            source.version = Some(Box::new(VersionInput {
                selection: SelectedVersion {
                    group: group.to_owned(),
                    task: row.task.clone(),
                    basis: row.alternative.basis.clone(),
                    decision: row.alternative.decision,
                    chosen: chosen.clone(),
                },
                paths: self.paths.clone(),
            }));
        }
        Ok(())
    }

    pub(super) fn prepare(
        request: &VersionsRequest,
        record: &Recorded<'_>,
        check_users: impl Fn(&mut Plan),
    ) -> Result<Self, &'static str> {
        if record.being_deleted(&request.thread) || record.archived(&request.thread) != Ok(false) {
            return Err(UNAVAILABLE);
        }
        let tasks = record
            .group_tasks(&request.thread, &request.group)
            .map_err(|_| CHECK_FAILED)?;
        if !(2..=MAX_ACTIVE_DELEGATES).contains(&tasks.len()) {
            return Err(UNAVAILABLE);
        }
        let mut versions = Vec::new();
        let mut copies = Vec::new();
        for task in tasks {
            let mut row = assignment(task)?;
            let copy = if row.blocked.is_none() {
                match owned_plan(&request.thread, &mut row, record, &check_users) {
                    Ok(mut plan) => plan.review.copies.pop().map(|owner| owner.copy),
                    Err(reason) => {
                        row.blocked = Some(reason.into());
                        None
                    }
                }
            } else {
                None
            };
            versions.push(row);
            copies.push(copy);
        }
        let first = &versions[0].alternative;
        if versions.iter().any(|row| {
            let version = &row.alternative;
            version.basis != first.basis
                || version.decision != first.decision
                || version.project != first.project
                || version.source_identity != first.source_identity
        }) {
            return Err(CHECK_FAILED);
        }
        let paths = record
            .version_paths(&request.thread, &request.group, &first.basis)
            .map_err(|_| CHECK_FAILED)?;
        let goal = record
            .version_goal(&first.project, &request.group)
            .map_err(|_| CHANGED)?
            .map(Box::new);
        Ok(Self {
            goal,
            versions,
            copies,
            paths,
        })
    }

    pub(super) fn inspect(self, request: VersionsRequest) -> Comparison {
        let revisions = self
            .copies
            .iter()
            .map(|copy| {
                copy.as_ref()
                    .map(|copy| version::revision(copy, Instant::now() + version::CHECK_TIME, &self.paths))
                    .transpose()
            })
            .collect();
        Comparison {
            request,
            plan: self,
            revisions,
        }
    }
}

impl super::Service {
    pub(in crate::service::mcp_tools) fn revised_goal_copy(&self, id: &str) -> Option<Plan> {
        let record = self.recorded();
        let (thread, group) = record.goal_alternative(id).ok()??;
        let mut row = record
            .group_tasks(&thread, &group)
            .ok()?
            .into_iter()
            .filter_map(|task| assignment(task).ok())
            .find(|row| row.copy.copy_id == id && row.blocked.is_none())?;
        let plan = owned_plan(&thread, &mut row, &record, &|plan| self.check_copy_users(plan)).ok()?;
        let chosen = row.alternative.chosen.as_ref()?;
        (chosen.goal_revision.is_some()
            && chosen.outcome == TurnState::Done
            && !row.same_turn()
            && row.latest.as_ref()?.turn == chosen.turn)
            .then_some(plan)
    }

    pub(in crate::service::mcp_tools) fn bind_goal_versions(
        &self,
        sources: &mut [Source],
        goal: &IntegrationGoal,
    ) -> Result<(), &'static str> {
        let record = self.recorded();
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for source in sources {
            if let Some(group) = record.goal_alternative(&source.copy.id).map_err(|_| CHECK_FAILED)? {
                groups.entry(group).or_default().push(source);
            }
        }
        for ((thread, group), mut members) in groups {
            let request = VersionsRequest {
                thread,
                group,
                review: None,
                selected: None,
            };
            let review = Review::prepare(&request, &record, |plan| self.check_copy_users(plan))?;
            if review
                .goal
                .as_ref()
                .is_none_or(|owner| owner.thread != goal.thread || owner.work() != goal.work())
            {
                return Err(CHANGED);
            }
            review.bind(&request.group, &mut members)?;
            if members.iter().any(|source| source.version.is_none()) {
                return Err(CHOOSE);
            }
        }
        Ok(())
    }
}

fn digest(review: &VersionReview) -> Result<String, &'static str> {
    let bytes = serde_json::to_vec(&(&review.thread, &review.group, &review.goal, &review.versions))
        .map_err(|_| CHECK_FAILED)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn choose(review: &mut VersionReview, tasks: &[String]) -> Result<(), &'static str> {
    if !review.can_choose() {
        return Err("Only an open goal can take a new choice. Review the goal first.");
    }
    if tasks
        .iter()
        .any(|id| !review.versions.iter().any(|row| row.task == *id && row.can_choose()))
    {
        return Err("Choose only finished versions from this comparison.");
    }
    let at = unix_now();
    let goal_revision = review.goal.as_ref().map(|goal| goal.current_revision);
    for row in &mut review.versions {
        row.alternative.decision = row.alternative.decision.checked_add(1).ok_or(CHECK_FAILED)?;
        if !tasks.contains(&row.task) {
            row.alternative.chosen = None;
        } else if !row.chosen_and_current()
            || row.alternative.chosen.as_ref().and_then(|choice| choice.goal_revision) != goal_revision
        {
            let turn = row.latest.as_ref().ok_or(CHANGED)?;
            row.alternative.chosen = Some(ChosenVersion {
                goal_revision,
                turn: turn.turn,
                outcome: turn.outcome.clone(),
                revision: row.revision.clone().ok_or(CHANGED)?,
                at,
            });
        }
    }
    Ok(())
}

impl Comparison {
    pub(super) fn finish(self, current: Review) -> Result<VersionReview, &'static str> {
        if current != self.plan {
            return Err(CHANGED);
        }
        let mut review = VersionReview {
            thread: self.request.thread,
            group: self.request.group,
            goal: current.goal,
            review: String::new(),
            versions: current.versions,
        };
        let mut changed = CHANGED;
        for (row, revision) in review.versions.iter_mut().zip(self.revisions) {
            match revision {
                Ok(revision) => row.revision = revision,
                Err(error) => {
                    if error == version::Unverified::TimedOut {
                        changed = error.message();
                    }
                    row.blocked = Some(error.message().into());
                }
            }
        }
        if let Some(tasks) = self.request.selected {
            if self.request.review.as_deref() != Some(&digest(&review)?) {
                return Err(changed);
            }
            choose(&mut review, &tasks)?;
        }
        review.review = digest(&review)?;
        Ok(review)
    }
}

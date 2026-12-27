use crate::project::copies::{removal::Plan, version};
use crate::service::record::Recorded;
use crate::service::wire::unix_now;
use crowbar_protocol::lever::{
    ChosenVersion, MAX_ACTIVE_DELEGATES, ProjectCopy, ProjectVersion, TaskState, TaskSummary, TurnState, VersionReview,
    VersionsRequest,
};
use sha2::{Digest, Sha256};
use std::time::Instant;

const UNAVAILABLE: &str = "Choose a group of alternatives in this thread.";
const CHANGED: &str = "The versions or your choice changed. Compare the versions again.";
const NO_COPY: &str = "This thread no longer owns the copy. Check its location.";
const CHECK_FAILED: &str = "Lever couldn’t read the record of these versions. Try again.";

#[derive(PartialEq, Eq)]
pub(super) struct Review {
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

fn owned_copy(
    parent: &str,
    row: &mut ProjectVersion,
    record: &Recorded<'_>,
    check_users: &impl Fn(&mut Plan),
) -> Result<ProjectCopy, &'static str> {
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
    let interrupted = continuation.as_ref().map_or(&row.assigned, |(_, task)| &task.state) == &TaskState::Interrupted;
    let revised = (latest.turn > child.turn && latest.outcome == TurnState::Done && !unsuccessful_revision)
        .then_some(latest.turn);
    let mut plan = record.version_plan(parent, &row.task, revised).map_err(|_| NO_COPY)?;
    check_users(&mut plan);
    let owner = plan.review.copies.pop().ok_or(NO_COPY)?;
    let copy = owner.copy;
    if copy.id != row.copy.copy_id
        || copy.project != row.alternative.project
        || copy.working.identity != row.alternative.working_identity
        || copy.source.identity != row.alternative.source_identity
        || copy.working.path != row.copy.copy_path
        || copy.source.path != row.copy.copy_source
        || !plan.review.copies.is_empty()
    {
        return Err(NO_COPY);
    }
    let needs_revision = interrupted && revised.is_none() && latest.outcome != TurnState::Working;
    row.latest = Some(latest);
    if needs_revision {
        return Err("The assignment was interrupted. Ask for another pass in the child thread before choosing it.");
    }
    if owner.blocked.is_some() || row.assigned.is_active() {
        return Err("This copy is in use. Finish or stop the work before choosing it.");
    }
    if !row.successful() || unsuccessful_revision {
        return Err("Only a finished, successful version can be chosen.");
    }
    Ok(copy)
}

impl Review {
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
                match owned_copy(&request.thread, &mut row, record, &check_users) {
                    Ok(copy) => Some(copy),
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
        Ok(Self {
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

fn digest(review: &VersionReview) -> Result<String, &'static str> {
    let bytes = serde_json::to_vec(&(&review.thread, &review.group, &review.versions)).map_err(|_| CHECK_FAILED)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn choose(review: &mut VersionReview, tasks: &[String]) -> Result<(), &'static str> {
    if tasks
        .iter()
        .any(|id| !review.versions.iter().any(|row| row.task == *id && row.can_choose()))
    {
        return Err("Choose only finished versions from this comparison.");
    }
    let at = unix_now();
    for row in &mut review.versions {
        row.alternative.decision = row.alternative.decision.checked_add(1).ok_or(CHECK_FAILED)?;
        if !tasks.contains(&row.task) {
            row.alternative.chosen = None;
        } else if !row.chosen_and_current() {
            let turn = row.latest.as_ref().ok_or(CHANGED)?;
            row.alternative.chosen = Some(ChosenVersion {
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

use super::{CatalogDirectory, RequestOutcome, Service, refused, storage};
use crate::service::instances::Slot;
use crate::store::WaitingTask;
use crowbar_protocol::lever::{DelegationSettings, ProjectCapacity};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct ProjectPlaces<'a> {
    free: Option<usize>,
    starting: BTreeSet<&'a str>,
}

impl Service {
    pub(in crate::service) fn assignment_limit(&self, project: Option<&str>) -> u8 {
        self.delegation_settings()
            .map_or(DelegationSettings::DEFAULT_PER_PROJECT, |settings| {
                project.map_or(settings.per_project, |id| settings.project_limit(id))
            })
    }

    pub(super) fn project_budget(&self, thread: &str) -> Result<Option<ProjectCapacity>, RequestOutcome> {
        let record = self.recorded();
        record
            .delegation_project(thread)
            .map_err(storage)?
            .map(|id| record.project_capacity(&id, self.assignment_limit(Some(&id))))
            .transpose()
            .map_err(storage)
    }

    pub(super) fn checked_project_budget(
        &self,
        thread: &str,
        directory: CatalogDirectory<'_>,
    ) -> Result<Option<ProjectCapacity>, RequestOutcome> {
        let budget = self.project_budget(thread)?;
        if budget.is_none()
            && !self
                .recorded()
                .projectless_assignment(thread, directory.projects().unwrap_or_default())
                .map_err(storage)?
        {
            return Err(refused(
                "Check the parent’s project and folder before giving this work.",
            ));
        }
        Ok(budget)
    }

    pub(super) fn answer_wait(&self, thread: &str) -> Result<Option<(String, u8)>, String> {
        let record = self.recorded();
        if !record.waits_for_delegates(thread) {
            return Ok(None);
        }
        let Some((task, project)) = record.answering_task(thread)? else {
            return Ok(None);
        };
        let limit = self.assignment_limit(Some(&project));
        let capacity = record.project_capacity(&project, limit)?;
        Ok((capacity.active >= usize::from(limit)).then_some((task, limit)))
    }

    pub(super) fn queue_needs_check(&mut self, waiting: &WaitingTask) -> Result<bool, String> {
        if !self.has_project_check_room() {
            return Ok(false);
        }
        let Some(parent) = self.recorded().meta(&waiting.parent)? else {
            return Ok(false);
        };
        let mode = self.access_now(&waiting.parent, &parent.mode);
        let revision = self.project_revision();
        Ok(self.turns.queue_policy_changed(&waiting.task.id, revision, mode))
    }

    pub(super) fn start_in_progress(&self, task: &str) -> bool {
        self.start_copy_of(task)
            .is_some_and(|copy| matches!(copy.slot, Slot::Ordered(_) | Slot::Made(..)))
            || self.task_start_check(task).is_some_and(|check| !check.policy_only)
    }

    pub(super) fn project_places<'a>(&self, due: &'a [WaitingTask]) -> BTreeMap<&'a str, ProjectPlaces<'a>> {
        let mut places = BTreeMap::<_, ProjectPlaces>::new();
        for waiting in due {
            let task = waiting.task.id.as_str();
            if let Some(project) = waiting.project.as_deref()
                && self.start_in_progress(task)
            {
                places.entry(project).or_default().starting.insert(task);
            }
        }
        places
    }

    pub(super) fn project_place<'a>(
        &mut self,
        waiting: &'a WaitingTask,
        remaining: &mut BTreeMap<&'a str, ProjectPlaces<'a>>,
        reserve: bool,
    ) -> Result<bool, String> {
        let Some(project) = waiting.project.as_deref() else {
            return Ok(true);
        };
        let limit = self.assignment_limit(Some(project));
        let places = remaining.entry(project).or_default();
        let free = match places.free.as_mut() {
            Some(free) => free,
            None => {
                let budget = self.recorded().project_capacity(project, limit)?;
                places.free.insert(usize::from(limit).saturating_sub(budget.active))
            }
        };
        let task = waiting.task.id.as_str();
        let starting = places.starting.remove(task);
        let retry = !starting && self.turns.retrying_copy(task);
        if *free == 0 || retry && *free <= places.starting.len() {
            if waiting.task.project_limit != Some(limit) {
                self.record().queue_project_wait(&waiting.task.id, project, limit)?;
            }
            return Ok(false);
        }
        if reserve {
            *free -= 1;
        }
        Ok(true)
    }
}

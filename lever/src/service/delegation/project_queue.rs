use super::{CatalogDirectory, RequestOutcome, Service, refused, storage};
use crate::store::WaitingTask;
use crowbar_protocol::lever::{DelegationSettings, ProjectCapacity};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

impl Service {
    pub(in crate::service) fn assignment_limit(&self, project: Option<&str>) -> u8 {
        self.delegation_settings()
            .map_or(DelegationSettings::DEFAULT_PER_PROJECT, |settings| {
                project.map_or(settings.per_project, |id| settings.project_limit(id))
            })
    }

    pub(super) fn project_budget(&self, thread: &str) -> Result<Option<ProjectCapacity>, RequestOutcome> {
        self.project_load(thread).map_err(storage)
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
                .projectless_assignment(thread, directory.folders.unwrap_or_default())
                .map_err(storage)?
        {
            return Err(refused(
                "Check the parent’s project and folder before giving this work.",
            ));
        }
        Ok(budget)
    }

    fn project_load(&self, thread: &str) -> Result<Option<ProjectCapacity>, String> {
        let record = self.recorded();
        record
            .delegation_project(thread)?
            .map(|id| record.project_capacity(&id, self.assignment_limit(Some(&id))))
            .transpose()
    }

    pub(super) fn answer_needs_project_place(&self, thread: &str) -> Result<bool, String> {
        Ok(self.recorded().waits_for_delegates(thread)
            && self
                .project_load(thread)?
                .is_some_and(|project| project.active >= usize::from(project.limit)))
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

    pub(super) fn take_project_place<'a>(
        &mut self,
        waiting: &'a WaitingTask,
        remaining: &mut BTreeMap<&'a str, usize>,
    ) -> Result<bool, String> {
        let Some(project) = waiting.project.as_deref() else {
            return Ok(true);
        };
        let limit = self.assignment_limit(Some(project));
        let free = match remaining.entry(project) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let budget = self.recorded().project_capacity(project, limit)?;
                entry.insert(usize::from(limit).saturating_sub(budget.active))
            }
        };
        if *free == 0 {
            if waiting.task.project_limit != Some(limit) {
                self.record().queue_project_wait(&waiting.task.id, project, limit)?;
            }
            return Ok(false);
        }
        *free -= 1;
        Ok(true)
    }
}

use super::Service;
use super::decode::SendRequest;
use super::wire::{RequestOutcome, error_outcome};
use crate::project::{Folder, ProjectError};
use crate::store::ThreadProject;
use crowbar_protocol::lever::{ErrorCode, NewThreadStart, ProjectStart, SetProjectStart};

fn project_error(error: ProjectError) -> RequestOutcome {
    error_outcome(error.code(), error.message())
}

fn changed() -> RequestOutcome {
    error_outcome(
        ErrorCode::ProjectError,
        "The project’s starting choices changed. Check them and try again.",
    )
}

pub(super) fn only_resets(current: &ProjectStart, next: &ProjectStart) -> bool {
    [
        (&next.instance, &current.instance),
        (&next.model, &current.model),
        (&next.effort, &current.effort),
        (&next.mode, &current.mode),
    ]
    .iter()
    .all(|(to, from)| to.is_none() || to == from)
        && next
            .switches
            .iter()
            .all(|(id, on)| current.switches.get(id) == Some(on))
}

impl Service {
    pub(super) fn project_preferences(
        &self,
        membership: Option<&ThreadProject>,
    ) -> Result<ProjectStart, RequestOutcome> {
        let id = match membership {
            Some(ThreadProject::Chosen(id)) => id,
            Some(ThreadProject::Matched(ids)) if ids.len() == 1 => &ids[0],
            _ => return Ok(ProjectStart::default()),
        };
        self.recorded()
            .project_start(id)
            .map(|(_, start)| start)
            .map_err(project_error)
    }

    pub(super) fn check_project_start(
        &mut self,
        change: &SetProjectStart,
        folders: Option<&[Folder]>,
    ) -> Result<(), RequestOutcome> {
        let (cwd, current) = self.recorded().project_start(&change.project).map_err(project_error)?;
        if change.expected != current {
            return Err(changed());
        }
        if only_resets(&change.expected, &change.start) {
            return Ok(());
        }
        self.recorded()
            .starting_project(Some(&change.project), folders.unwrap_or_default())
            .map_err(project_error)?;
        let start = &change.start;
        let instance = self.resolve_query_instance(start.instance.as_deref())?;
        if let Some(checked) = folders {
            self.select_catalog_folder(&instance.id, &cwd, crate::project::FolderFingerprint::checked(checked));
        }
        crate::settings::validate_new_thread(&NewThreadStart {
            remembered_modes: Default::default(),
            instance: Some(instance.id.clone()),
            model: start.model.clone(),
            effort: start.effort.clone(),
            mode: start.mode.clone(),
            switches: start.switches.clone(),
        })
        .map_err(|msg| error_outcome(ErrorCode::InvalidRequest, &msg))?;
        self.first_choices(&instance.id, &cwd, start, super::catalog::StartRequest::Preference)?;
        Ok(())
    }

    pub(super) fn project_start_folder(&self, change: &SetProjectStart) -> Result<Option<String>, RequestOutcome> {
        if only_resets(&change.expected, &change.start) {
            return Ok(None);
        }
        self.recorded()
            .project_start(&change.project)
            .map(|(cwd, _)| Some(cwd))
            .map_err(project_error)
    }

    pub(super) fn checked_start_for_send(&self, request: &SendRequest) -> Result<ProjectStart, RequestOutcome> {
        let Some(expected) = &request.expected_start else {
            return Ok(ProjectStart::default());
        };
        let default = self.default_instance_id();
        let seen = |start: &ProjectStart| {
            let mut start = start.clone();
            if request.switches.is_none() {
                start.switches.clear();
                if start.is_empty() {
                    start.instance.clone_from(&default);
                }
            }
            start
        };
        let current = self
            .project_preferences(request.project.as_ref())?
            .for_send(default.as_deref());
        if seen(expected) != seen(&current) {
            return Err(changed());
        }
        Ok(current)
    }
}

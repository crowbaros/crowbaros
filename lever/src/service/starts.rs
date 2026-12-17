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

fn only_resets(change: &SetProjectStart) -> bool {
    let current = &change.expected;
    let next = &change.start;
    [
        (&next.instance, &current.instance),
        (&next.model, &current.model),
        (&next.effort, &current.effort),
        (&next.mode, &current.mode),
    ]
    .iter()
    .all(|(to, from)| to.is_none() || to == from)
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
        if only_resets(change) {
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
            instance: Some(instance.id.clone()),
            model: start.model.clone(),
            effort: start.effort.clone(),
            mode: start.mode.clone(),
        })
        .map_err(|msg| error_outcome(ErrorCode::InvalidRequest, &msg))?;
        self.first_choices(&instance.id, &cwd, start, super::catalog::StartRequest::Preference)?;
        Ok(())
    }

    pub(super) fn project_start_folder(&self, change: &SetProjectStart) -> Result<Option<String>, RequestOutcome> {
        if only_resets(change) {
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
        let project = self.project_preferences(request.project.as_ref())?;
        let current = project.clone().for_send(self.default_instance_id().as_deref());
        let matches_saved = **expected == project
            && request
                .instance
                .as_ref()
                .is_none_or(|id| Some(id) == current.instance.as_ref());
        if **expected != current && !matches_saved {
            return Err(changed());
        }
        Ok(current)
    }
}

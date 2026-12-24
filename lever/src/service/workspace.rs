use super::Service;
use super::requests::can_record_scope;
use super::wire::{RequestOutcome, error_outcome};
use crate::project::{ProjectError, copies};
use crowbar_protocol::lever::{
    CopyStart, CreateProjectCopy, ErrorCode, LaunchCopy, LaunchWorkspace, ProjectCopy, WriteScope,
};
use std::path::Path;

const UNAVAILABLE: &str = "Choose an available managed copy of this project.";

/// Where new work goes once the person's or the Agent's choice is checked.
pub(super) enum Workspace {
    Root(String),
    Create(Box<CreateProjectCopy>),
    Managed(Box<ProjectCopy>),
}

fn invalid(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::InvalidRequest, message)
}

pub(super) fn project_refusal(error: &ProjectError) -> RequestOutcome {
    match error {
        ProjectError::Storage(_) => error_outcome(ErrorCode::StorageError, "Could not read or save the launch record."),
        _ => error_outcome(error.code(), error.message()),
    }
}

pub(super) fn label(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains(crate::mcp::unsafe_launch_character) && can_record_scope(text)
}

fn copy_id<'a>(id: Option<&'a str>, path: Option<&'a str>) -> Result<&'a str, RequestOutcome> {
    match (id, path) {
        (Some(id), None) if copies::valid_id(id) && label(id) => return Ok(id),
        (None, Some(path)) if path.len() <= 4096 && label(path) && Path::new(path).is_absolute() => {
            if let Some(id) = Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|id| copies::valid_id(id))
            {
                return Ok(id);
            }
        }
        _ => {}
    }
    Err(invalid("Choose one managed copy by id or its exact working path."))
}

fn new_copy(project: &str, folder: &str, options: &LaunchCopy) -> Result<Workspace, RequestOutcome> {
    let request = CreateProjectCopy {
        project: project.to_owned(),
        key: format!("launch-{}", crate::sys::random_hex(12)),
        folder: Some(options.folder.as_deref().unwrap_or(folder).to_owned()),
        start: copies::launch_start(options).map_err(|error| project_refusal(&error))?,
        branch: options.branch.clone(),
        exclude: options.exclude.clone(),
    };
    copies::validate(&request).map_err(|error| project_refusal(&error))?;
    if request
        .folder
        .iter()
        .chain(&request.branch)
        .chain(&request.exclude)
        .any(|s| !label(s))
        || matches!(&request.start, CopyStart::Branch(s) | CopyStart::Revision(s) if !label(s))
    {
        return Err(invalid("Choose readable, single-line copy options."));
    }
    Ok(Workspace::Create(Box::new(request)))
}

impl Service {
    /// Turns a choice of where to work into the project's folder, a copy to
    /// make or a copy that is there. Without a choice the project's own
    /// setting decides. This starts no copy and claims none.
    pub(super) fn resolve_workspace(
        &self,
        project: &str,
        folder: &str,
        choice: Option<&LaunchWorkspace>,
    ) -> Result<Workspace, RequestOutcome> {
        let found = self
            .recorded()
            .launch_project(Some(project), Some(folder))
            .map_err(|error| project_refusal(&error))?;
        match choice {
            Some(LaunchWorkspace::Root { folder: chosen }) => {
                Ok(Workspace::Root(chosen.as_deref().unwrap_or(folder).to_owned()))
            }
            Some(LaunchWorkspace::Copy(options)) => new_copy(project, folder, options),
            Some(LaunchWorkspace::ExistingCopy { id, path }) => {
                let id = copy_id(id.as_deref(), path.as_deref())?;
                let copy = self
                    .recorded()
                    .managed_copy(project, id)
                    .map_err(|error| project_refusal(&error))?;
                if path.as_ref().is_some_and(|path| *path != copy.working.path)
                    || self.pending_copy_key(project) == Some(copy.key.as_str())
                {
                    return Err(error_outcome(ErrorCode::Refused, UNAVAILABLE));
                }
                Ok(Workspace::Managed(copy))
            }
            None if found.workspace == "copy" => new_copy(project, folder, &LaunchCopy::default()),
            None => Ok(Workspace::Root(folder.to_owned())),
        }
    }

    /// Whether a thread in this mode can change files, as far as its mode says.
    pub(super) fn mode_writes(mode: &str) -> bool {
        mode != "plan"
            && crowbar_protocol::lever::AccessMode::parse(mode)
                .is_none_or(|access| access.writes != WriteScope::ReadOnly)
    }
}

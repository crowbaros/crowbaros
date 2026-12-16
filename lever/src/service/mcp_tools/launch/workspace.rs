use super::request::{label, project_error};
use super::{CHANGED, Destination, LaunchThread, RequestOutcome, Service, Source, invalid, refused};
use crate::project::copies;
use crowbar_protocol::lever::{CopyStart, CreateProjectCopy, LaunchCopy, LaunchWorkspace, ProjectCopy};
use std::path::Path;

pub(super) enum Workspace {
    Root,
    Create(Box<CreateProjectCopy>),
    Managed(Box<ProjectCopy>),
}

fn clean_start(options: &LaunchCopy) -> Result<CopyStart, RequestOutcome> {
    if usize::from(options.start.is_some())
        + usize::from(options.base_ref.is_some())
        + usize::from(options.start_from_origin)
        > 1
    {
        return Err(invalid(
            "Choose one starting point with start, base_ref or start_from_origin.",
        ));
    }
    if options.start_from_origin {
        return Ok(CopyStart::RemoteDefault);
    }
    if let Some(reference) = &options.base_ref {
        return Ok(
            if reference == "HEAD" || (reference.len() == 40 && reference.bytes().all(|b| b.is_ascii_hexdigit())) {
                CopyStart::Revision(reference.clone())
            } else {
                CopyStart::Branch(reference.strip_prefix("refs/heads/").unwrap_or(reference).into())
            },
        );
    }
    Ok(options.start.clone().unwrap_or_default())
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

impl Workspace {
    pub(super) fn choose(
        service: &Service,
        args: &LaunchThread,
        source: Option<&Source>,
        destination: &Destination,
    ) -> Result<Self, RequestOutcome> {
        let recorded = service.recorded();
        let saved = recorded
            .saved_workspace(source.map(|s| s.thread.as_str()), args)
            .map_err(project_error)?;
        let selected = saved.as_ref().or(args.workspace.as_ref());
        let project = destination.project.as_ref();
        if matches!(selected, Some(LaunchWorkspace::Root {}))
            || (selected.is_none() && project.is_none_or(|p| p.workspace == "root"))
        {
            return Ok(Self::Root);
        }
        let project = project.ok_or_else(|| invalid("Choose a registered project folder for a separate copy."))?;
        if let Some(LaunchWorkspace::ExistingCopy { id, path }) = selected {
            let id = copy_id(id.as_deref(), path.as_deref())?;
            let copy = recorded.managed_copy(&project.id, id).map_err(project_error)?;
            if path.as_ref().is_some_and(|path| *path != copy.working.path)
                || (saved.is_none() && service.pending_copy_key(&project.id) == Some(copy.key.as_str()))
            {
                return Err(refused("Choose an available managed copy of this project."));
            }
            return Ok(Self::Managed(copy));
        }
        let default = LaunchCopy::default();
        let options = match selected {
            Some(LaunchWorkspace::Copy(options)) => options.as_ref(),
            None if project.workspace == "copy" => &default,
            _ => return Err(invalid("Choose the project folder or a separate copy.")),
        };
        if args.cwd.is_some() && options.folder.is_some() {
            return Err(invalid(
                "Choose the source folder with cwd or project and workspace.folder.",
            ));
        }
        let request = CreateProjectCopy {
            project: project.id.clone(),
            key: format!("launch-{}", crate::sys::random_hex(12)),
            folder: Some(options.folder.as_ref().unwrap_or(&destination.cwd).clone()),
            start: clean_start(options)?,
            branch: options.branch.clone(),
            exclude: options.exclude.clone(),
        };
        copies::validate(&request).map_err(project_error)?;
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
        Ok(Self::Create(Box::new(request)))
    }

    pub(super) fn copy(&self) -> Option<&ProjectCopy> {
        match self {
            Self::Managed(copy) => Some(copy),
            _ => None,
        }
    }

    pub(super) fn cwd<'a>(&'a self, destination: &'a Destination) -> &'a str {
        self.copy().map_or(&destination.cwd, |copy| &copy.working.path)
    }

    pub(super) fn destination(
        &self,
        service: &Service,
        args: &LaunchThread,
        mut destination: Destination,
    ) -> Result<Destination, RequestOutcome> {
        let folder = match self {
            Self::Root => return Ok(destination),
            Self::Create(request) => request.folder.as_deref().ok_or_else(|| refused(CHANGED))?,
            Self::Managed(copy) => &copy.source.path,
        };
        if folder != destination.cwd {
            if args.cwd.is_some() {
                return Err(refused("This copy came from another project folder. Check the source."));
            }
            let id = destination.project_id().ok_or_else(|| refused(CHANGED))?;
            let project = service
                .recorded()
                .launch_project(Some(id), Some(folder))
                .map_err(project_error)?;
            destination.cwd.clone_from(&project.folder.path);
            destination.project = Some(project);
        }
        if let Some(copy) = self.copy() {
            let project = destination.project.as_ref().ok_or_else(|| refused(CHANGED))?;
            if project.id != copy.project
                || project.folder.identity != copy.source.identity
                || !label(&copy.source.path)
                || !label(&copy.working.path)
                || copy.git.as_ref().is_some_and(|git| !label(&git.branch))
                || matches!(&copy.start, CopyStart::Branch(s) | CopyStart::Revision(s) if !label(s))
                || service
                    .recorded()
                    .managed_copy(&project.id, &copy.id)
                    .map_err(project_error)?
                    .as_ref()
                    != copy
            {
                return Err(refused(CHANGED));
            }
        }
        Ok(destination)
    }
}

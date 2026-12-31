use super::request::{label, project_error};
use super::{CHANGED, Destination, LaunchThread, RequestOutcome, Service, invalid, refused};
pub(super) use crate::service::workspace::Workspace;
use crowbar_protocol::lever::{CopyStart, LaunchWorkspace, ProjectCopy};

fn chosen_folder(workspace: Option<&LaunchWorkspace>) -> Option<&String> {
    match workspace? {
        LaunchWorkspace::Root { folder } => folder.as_ref(),
        LaunchWorkspace::Copy(options) => options.folder.as_ref(),
        LaunchWorkspace::ExistingCopy { .. } | LaunchWorkspace::SystemCopy {} => None,
    }
}

impl Workspace {
    pub(super) fn choose(
        service: &Service,
        args: &LaunchThread,
        destination: &Destination,
        saved: Option<&LaunchWorkspace>,
    ) -> Result<Self, RequestOutcome> {
        let Some(project) = destination.project_id() else {
            return match args.workspace {
                None | Some(LaunchWorkspace::Root { folder: None }) => Ok(Self::Root(destination.cwd.clone())),
                _ => Err(invalid("Choose a registered project folder for a separate copy.")),
            };
        };
        if let Some(LaunchWorkspace::ExistingCopy { id: Some(id), .. }) = saved {
            return service
                .recorded()
                .managed_copy(project, id)
                .map(Self::Managed)
                .map_err(project_error);
        }
        let selected = match (saved, &args.workspace) {
            (Some(_), Some(root @ LaunchWorkspace::Root { .. })) => Some(root),
            _ => saved.or(args.workspace.as_ref()),
        };
        if args.cwd.is_some() && chosen_folder(selected).is_some() {
            return Err(invalid(
                "Choose the source folder with cwd or project and workspace.folder.",
            ));
        }
        service.resolve_workspace(project, &destination.cwd, selected)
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
            Self::Root(folder) => folder,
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

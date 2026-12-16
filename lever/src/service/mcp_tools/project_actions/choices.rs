use super::{
    ActionFolders, ActionProject, Caller, CheckedActions, Operation, PendingProjectAction, Plan, ProjectRow,
    RequestOutcome, Service, UNAVAILABLE, WireReply, invalid, mcp, project_error, refused,
};
use crate::service::requests::can_record_scope;
use crowbar_protocol::lever::{ListProjects, ProjectCopies, SetProjectStart, UpdateProject};

fn label(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value.contains(mcp::unsafe_launch_character)
        && can_record_scope(value)
}

fn validate(change: &UpdateProject) -> Result<(), RequestOutcome> {
    if change.name.is_none()
        && change.pinned.is_none()
        && change.scripts.is_none()
        && change.defaults.is_none()
        && change.trusted_setup.is_none()
    {
        return Err(invalid("Choose what to update in the project."));
    }
    if change
        .name
        .as_deref()
        .is_some_and(|name| !label(name, 128) || name.trim() != name)
    {
        return Err(invalid("Give a single-line project name of up to 128 bytes."));
    }
    if let Some(scripts) = &change.scripts {
        if scripts.len() > 16 || serde_json::to_vec(scripts).map_or(true, |s| s.len() > 12 * 1024) {
            return Err(invalid("Save up to 16 project actions in 12 KiB of JSON."));
        }
        for script in scripts {
            if !label(&script.id, 128)
                || !label(&script.name, 128)
                || script.icon.as_deref().is_some_and(|text| !label(text, 128))
                || script.folder.as_deref().is_some_and(|path| !label(path, 4096))
                || !label(&script.command, 4096)
            {
                return Err(invalid(
                    "Use readable action names, IDs and icons up to 128 bytes, and single-line commands and folders up to 4 KiB.",
                ));
            }
        }
    }
    if change.trusted_setup.as_ref().is_some_and(|grants| {
        grants.len() > 16
            || grants
                .iter()
                .any(|g| !label(&g.script_id, 128) || !label(&g.command, 4096) || !label(&g.copy_path, 4096))
    }) {
        return Err(invalid("Choose up to 16 exact setup commands and copies."));
    }
    Ok(())
}

fn list(service: &Service, caller: &Caller, query: &ListProjects) -> Result<Plan, RequestOutcome> {
    let limit = query.limit.unwrap_or(8);
    if !(1..=16).contains(&limit) || query.search.as_deref().is_some_and(|text| text.len() > 256) {
        return Err(invalid("Choose a limit from 1 to 16 and search with up to 256 bytes."));
    }
    let id = caller.owner(service)?;
    let owner = match (caller.thread(), id.as_deref()) {
        (None, _) => None,
        (Some((thread, _)), Some(id)) => Some((thread, id)),
        (Some(_), None) => {
            return Ok(Plan::Page {
                rows: Vec::new(),
                cursor: None,
            });
        }
    };
    let record = service.recorded();
    let mut ids = record.project_page(query, owner, limit + 1).map_err(project_error)?;
    let cursor = (ids.len() > limit as usize).then(|| query.cursor.unwrap_or_default().saturating_add(limit));
    ids.truncate(limit as usize);
    let mut rows = Vec::new();
    for (id, count) in ids {
        let project = record.action_project(&id).map_err(project_error)?;
        let copies = record
            .project_copies(
                &ProjectCopies {
                    project: id.clone(),
                    id: None,
                    before: None,
                },
                service.pending_copy_key(&id),
            )
            .map_err(project_error)?;
        rows.push(ProjectRow { project, count, copies });
    }
    Ok(Plan::Page { rows, cursor })
}

fn selected_project(service: &Service, caller: &Caller, selected: &str) -> Result<ActionProject, RequestOutcome> {
    if !label(selected, 256) {
        return Err(invalid("Choose a project ID or name."));
    }
    let record = service.recorded();
    let project = record.launch_project(Some(selected), None);
    let selected = if caller.thread().is_some() {
        let owner = caller.owner(service)?.ok_or_else(|| refused(UNAVAILABLE))?;
        project
            .ok()
            .filter(|p| p.id == owner)
            .ok_or_else(|| refused(UNAVAILABLE))?
    } else {
        project.map_err(project_error)?
    };
    if !label(&selected.name, 256) || !label(&selected.folder.path, 4096) {
        return Err(refused("Choose a project with a readable name and folder."));
    }
    record.action_project(&selected.id).map_err(project_error)
}

impl Operation {
    pub(super) fn prepare(&self, service: &Service, caller: &Caller) -> Result<Plan, RequestOutcome> {
        match self {
            Self::List(query) => list(service, caller, query),
            Self::Update(change) => {
                validate(change)?;
                let current = selected_project(service, caller, &change.project)?;
                let next = current
                    .edited(change, |path| {
                        service
                            .recorded()
                            .action_copy(&current.id, path, service.pending_copy_key(&current.id))
                    })
                    .map_err(project_error)?;
                Ok(Plan::Edit {
                    current: Box::new(current),
                    next: Box::new(next),
                })
            }
        }
    }
}

impl PendingProjectAction {
    pub(super) fn prepare_folders(&self, service: &Service, job: &mut ActionFolders) -> Result<(), RequestOutcome> {
        match &self.plan {
            Plan::Page { rows, .. } => {
                job.rows.clone_from(rows);
                if let Some((_, cwd)) = self.caller.thread() {
                    job.rules = Some(service.review_folders(cwd.to_owned()));
                }
            }
            Plan::Edit { next, .. } => {
                job.rules = Some(service.review_folders(next.primary.path.clone()));
                job.targets.push(next.primary.clone());
                if let Operation::Update(change) = &self.operation {
                    if change.scripts.is_some() || change.trusted_setup.is_some() {
                        for script in &next.scripts {
                            let root = next.root(script).map_err(project_error)?;
                            if !job.targets.contains(root) {
                                job.targets.push(root.clone());
                            }
                        }
                    }
                    if change.trusted_setup.is_some() {
                        job.targets.extend(next.trusted_destinations().cloned());
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn detail(&self) -> Result<(&'static str, String), RequestOutcome> {
        let (Operation::Update(change), Plan::Edit { current, next }) = (&self.operation, &self.plan) else {
            return Err(refused(UNAVAILABLE));
        };
        let mut lines = vec![
            format!("Project    {} ({})", current.name, current.id),
            format!("Folder    {}", current.primary.path),
        ];
        if let Some(name) = &change.name {
            lines.push(format!("New name    {name}"));
        }
        if let Some(pinned) = change.pinned {
            lines.push(if pinned { "Pin the project" } else { "Unpin the project" }.into());
        }
        if let Some(scripts) = &change.scripts {
            lines.push("Replace the saved actions. Nothing runs or gains trust.".into());
            for removed in current.scripts.iter().filter(|s| !scripts.iter().any(|n| n.id == s.id)) {
                lines.push(format!("Remove    {} ({})", removed.name, removed.id));
            }
            for script in scripts {
                let folder = &next.root(script).map_err(project_error)?.path;
                lines.push(format!("Action    {} ({})", script.name, script.id));
                if let Some(icon) = &script.icon {
                    lines.push(format!("Icon    {icon}"));
                }
                lines.push(format!("Folder    {folder}"));
                if script.run_on_copy_create {
                    lines.push("Proposed for copy setup".into());
                }
                lines.push(format!("Command    {}", script.command));
            }
        }
        Ok((mcp::UPDATE_PROJECT_TITLE, lines.join("\n")))
    }

    pub(super) fn apply(
        self,
        service: &mut Service,
        checked: &CheckedActions,
    ) -> Result<RequestOutcome, RequestOutcome> {
        let (Operation::Update(change), Plan::Edit { current, next }) = (self.operation, self.plan) else {
            return Err(refused(UNAVAILABLE));
        };
        if let Some(start) = change.defaults {
            service.check_project_start(
                &SetProjectStart {
                    project: current.id.clone(),
                    expected: current.defaults.clone(),
                    start,
                },
                Some(&checked.primary),
            )?;
        }
        let revision = next.revision().map_err(project_error)?;
        let projects = service
            .record()
            .save_action_project(&current, &next)
            .map_err(project_error)?;
        Ok(RequestOutcome {
            reply: Some(
                WireReply::ProjectUpdated {
                    project: next.id,
                    revision,
                }
                .into(),
            ),
            ..crate::service::projects::saved(Some(current.id), projects)
        })
    }
}

use super::{
    ActionFolders, Caller, CheckedActions, Operation, PendingProjectAction, Plan, ProjectError, ProjectRow,
    RequestOutcome, Service, UNAVAILABLE, WireReply, invalid, label, mcp, project_error, refused, selected_project,
    stale,
};
use crowbar_protocol::lever::{
    ListProjects, MAX_PROJECT_ACTION_COMMAND_BYTES as MAX_COMMAND, MAX_PROJECT_ACTION_NAME_BYTES as MAX_NAME,
    ProjectCopies, ProjectIcon, ProjectScript, SetProjectStart, UpdateProject,
};

fn validate(change: &UpdateProject) -> Result<(), RequestOutcome> {
    if change.name.is_none()
        && change.pinned.is_none()
        && change.icon.is_none()
        && change.scripts.is_none()
        && change.defaults.is_none()
        && change.trusted_setup.is_none()
    {
        return Err(invalid("Choose what to update in the project."));
    }
    if change
        .name
        .as_deref()
        .is_some_and(|name| !label(name, 128) || !UpdateProject::valid_name(name))
    {
        return Err(invalid("Give a single-line project name of up to 128 bytes."));
    }
    if matches!(change.icon, Some(ProjectIcon::Other(_))) {
        return Err(invalid("Choose an available project icon."));
    }
    if let Some(scripts) = &change.scripts {
        if !ProjectScript::fit(scripts) {
            return Err(invalid("Save up to 16 project actions in 12 KiB of JSON."));
        }
        for script in scripts {
            if !label(&script.id, MAX_NAME)
                || !label(&script.name, MAX_NAME)
                || script.icon.as_deref().is_some_and(|text| !label(text, MAX_NAME))
                || script.folder.as_deref().is_some_and(|path| !label(path, MAX_COMMAND))
                || !label(&script.command, MAX_COMMAND)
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
                &service.pending_copy_keys(&id),
                false,
            )
            .map_err(project_error)?;
        rows.push(ProjectRow { project, count, copies });
    }
    Ok(Plan::Page { rows, cursor })
}

impl Operation {
    pub(super) fn prepare(&self, service: &Service, caller: &Caller) -> Result<Plan, RequestOutcome> {
        match self {
            Self::List(query) => list(service, caller, query),
            Self::Run(run) => super::execution::prepare_run(service, caller, run),
            Self::Check(run, point, goal) => {
                super::execution::prepare_check(service, caller, run, point, goal.as_ref())
            }
            Self::Integrate(request, task) => super::integration::prepare(service, caller, request, task.as_deref()),
            Self::Update(change) => {
                validate(change)?;
                let current = selected_project(service, caller, &change.project)?;
                let next = current
                    .edited(change, |path| {
                        service
                            .recorded()
                            .action_copy(&current.id, path, &service.pending_copy_keys(&current.id))
                    })
                    .map_err(|error| match error {
                        ProjectError::Changed(agent) => stale(
                            caller,
                            "The project changed, so nothing was saved. Check its actions and try again.",
                            agent,
                        ),
                        error => project_error(error),
                    })?;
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
                    let rules = service.folder_rules(cwd.to_owned());
                    if !rules.rules.is_empty() {
                        let owner = self.caller.owner(service)?.ok_or_else(|| refused(UNAVAILABLE))?;
                        let project = service.recorded().action_project(&owner).map_err(project_error)?;
                        job.targets.push(project.primary);
                        job.targets.extend(project.folders);
                    }
                    job.rules = Some(rules);
                }
            }
            Plan::Integrate(plan) => {
                if let Some(first) = plan.sources.first() {
                    job.targets.push(first.copy.source.clone());
                    if plan.parent.is_some() {
                        job.rules = Some(service.folder_rules(first.copy.source.path.clone()));
                        job.targets.push(first.copy.working.clone());
                        job.copy = Some(Box::new(first.copy.clone()));
                    }
                }
            }
            Plan::Run(run) => {
                job.rules = Some(service.folder_rules(run.source.path.clone()));
                job.copy.clone_from(&run.copy);
                job.targets.push(run.source.clone());
                if run.destination != run.source {
                    job.targets.push(run.destination.clone());
                }
            }
            Plan::Edit { current, next } => {
                let Operation::Update(change) = &self.operation else {
                    return Err(refused(UNAVAILABLE));
                };
                let labels_need_no_folder = self.caller.thread().is_none()
                    || (change.name.is_none() && change.pinned.is_none() && change.icon.is_none());
                if change.trusted_setup.as_ref().is_none_or(Vec::is_empty)
                    && crate::service::starts::only_resets(&current.defaults, &next.defaults)
                    && change.scripts.is_none()
                    && labels_need_no_folder
                {
                    return Ok(());
                }
                job.rules = Some(service.folder_rules(next.primary.path.clone()));
                job.targets.push(next.primary.clone());
                if change.scripts.is_some() || change.trusted_setup.is_some() {
                    let existing = current.scripts.iter().filter(|_| self.caller.thread().is_some());
                    for script in existing.chain(&next.scripts) {
                        let root = next.root(script).map_err(project_error)?;
                        if !job.targets.contains(root) {
                            job.targets.push(root.clone());
                        }
                    }
                }
                if change.trusted_setup.is_some() {
                    job.targets.extend(next.trusted_destinations().cloned());
                    job.grants.clone_from(&next.grants);
                }
            }
        }
        Ok(())
    }

    pub(super) fn detail(&self) -> Result<(&'static str, String), RequestOutcome> {
        if let Plan::Run(run) = &self.plan {
            return Ok((mcp::RUN_PROJECT_SCRIPT_TITLE, run.detail()));
        }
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
        peer: u64,
        service: &mut Service,
        checked: &CheckedActions,
    ) -> Result<RequestOutcome, RequestOutcome> {
        if matches!(self.plan, Plan::Integrate(_)) {
            return service.start_integration(peer, self, checked);
        }
        if let Plan::Run(run) = self.plan {
            return run.start(service, peer, self.caller, checked, self.revision);
        }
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

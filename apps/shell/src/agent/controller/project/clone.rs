use super::{
    AgentCommand, AgentEffect, AgentState, CloneJob, ClonePlan, CloneStep, FocusTarget, GitCloneArgs, ProjectFormState,
    ProjectPanel, join_project_place, validate_project_form,
};
use crowbar_actions::{
    ActionError, ErrorKind,
    git::{ClonedRepository, repository_name, validate_clone},
};
use crowbar_fs::new_folder::MAX_NAME_BYTES;
use crowbar_protocol::lever::DirectoryIdentity;

fn suggestion(remote: &str) -> &str {
    repository_name(remote)
        .ok()
        .filter(|name| name.len() <= MAX_NAME_BYTES)
        .unwrap_or_default()
}

impl ProjectFormState {
    pub(in crate::agent::controller) fn remote_changed(&mut self, remote: String, effects: &mut Vec<AgentEffect>) {
        let ProjectPanel::Clone(CloneStep::Edit(previous)) = &mut self.panel else {
            return;
        };
        let offered = suggestion(&remote).to_owned();
        let follows = self.name.is_empty() || self.name == suggestion(previous);
        *previous = if repository_name(&remote).is_ok() {
            remote
        } else {
            String::new()
        };
        if follows && self.name != offered {
            effects.push(AgentEffect::SetProjectNameText(offered.clone()));
            self.name = offered;
            if let Some(place) = self.place.as_deref() {
                self.folder = join_project_place(place, &self.name);
            }
        }
        self.checking = None;
        self.clone_notice = None;
        self.error = None;
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn check_clone(&self, args: &GitCloneArgs) -> Result<(), String> {
        validate_clone(args).map_err(|e| e.message)?;
        if args.shell_request().is_none() {
            return Err("The remote and destination are too long. Choose shorter paths.".into());
        }
        if self
            .saved
            .iter()
            .any(|p| p.primary == args.destination || p.folders.contains(&args.destination))
        {
            return Err("A project already uses this folder. Choose another destination.".into());
        }
        Ok(())
    }

    pub(crate) fn clone_request(&self) -> Result<GitCloneArgs, String> {
        let ProjectPanel::Clone(CloneStep::Edit(remote)) = &self.panel else {
            return Err("Enter a Git remote.".into());
        };
        validate_project_form(&self.name, &self.folder, self.place.as_deref())?;
        let destination = if let Some(name) = self.folder.strip_prefix("~/") {
            let home = self
                .browse_home
                .as_deref()
                .ok_or("Use an absolute path until Lever reports your home folder.")?;
            format!("{}/{name}", home.trim_end_matches('/'))
        } else {
            self.folder.clone()
        };
        let args = GitCloneArgs {
            remote: remote.clone(),
            destination,
        };
        self.check_clone(&args)?;
        Ok(args)
    }

    pub(in crate::agent::controller) fn review_clone(&mut self, effects: &mut Vec<AgentEffect>) {
        if !matches!(self.panel, ProjectPanel::Clone(CloneStep::Edit(_)))
            || self.saving
            || self.browse_open
            || self.browse_loading
            || self.checking.is_some()
        {
            return;
        }
        self.clone_notice = None;
        match self.clone_request() {
            Ok(args) => {
                self.error = None;
                self.folder_request += 1;
                self.checking = Some(self.folder_request);
                effects.push(AgentEffect::CheckClone {
                    request: self.folder_request,
                    args,
                });
            }
            Err(why) => self.refuse(why, FocusTarget::ProjectName),
        }
    }

    pub(in crate::agent::controller) fn refuse(&mut self, why: String, field: FocusTarget) {
        self.error = Some(why);
        self.refused = Some(field);
    }

    pub(crate) fn refusal(&self, field: FocusTarget) -> Option<&str> {
        let editing = matches!(self.panel, ProjectPanel::Clone(CloneStep::Edit(_)));
        self.error.as_deref().filter(|_| editing && self.refused == Some(field))
    }

    pub(in crate::agent::controller) fn clone_checked(
        &mut self,
        request: u64,
        result: Result<ClonePlan, ActionError>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if self.checking != Some(request) {
            return;
        }
        self.checking = None;
        let (why, field) = match result {
            Ok(plan) => match self.check_clone(&plan.args) {
                Ok(()) => {
                    self.panel = ProjectPanel::Clone(CloneStep::Review(plan));
                    effects.push(AgentEffect::Focus(FocusTarget::Surface));
                    return;
                }
                Err(why) => (why, FocusTarget::ProjectName),
            },
            Err(error) if matches!(error.kind, ErrorKind::Unavailable | ErrorKind::IoError) => {
                (error.message, FocusTarget::ProjectParent)
            }
            Err(error) => (error.message, FocusTarget::ProjectName),
        };
        self.refuse(why, field);
        effects.push(AgentEffect::Focus(field));
    }

    pub(in crate::agent::controller) fn edit_clone(&mut self, effects: &mut Vec<AgentEffect>) {
        if let ProjectPanel::Clone(CloneStep::Review(plan)) = &self.panel {
            self.panel = ProjectPanel::Clone(CloneStep::Edit(plan.args.remote.clone()));
            self.error = None;
            effects.push(AgentEffect::Focus(FocusTarget::ProjectRemote));
        }
    }

    pub(crate) fn clone_available(&self, state: &AgentState) -> bool {
        state.connected() && state.configured() && !state.loading() && !self.saving
    }

    pub(in crate::agent::controller) fn confirm_clone(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        let ProjectPanel::Clone(CloneStep::Review(plan)) = &self.panel else {
            return;
        };
        if !self.clone_available(state) || self.browse_loading {
            return;
        }
        if let Err(why) = self.check_clone(&plan.args) {
            self.edit_clone(effects);
            self.refuse(why, FocusTarget::ProjectName);
            effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
            return;
        }
        let job = CloneJob::new(plan.args.clone());
        self.panel = ProjectPanel::Clone(CloneStep::Running(job.clone()));
        self.error = None;
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
        effects.push(AgentEffect::CloneRepository(job));
    }

    pub(in crate::agent::controller) fn cancel_clone(&self) {
        if let ProjectPanel::Clone(CloneStep::Running(job)) = &self.panel {
            job.cancel();
        }
    }

    pub(in crate::agent::controller) fn finish_clone(
        &mut self,
        job: CloneJob,
        result: Result<DirectoryIdentity, ActionError>,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        if !matches!(&self.panel, ProjectPanel::Clone(CloneStep::Running(current)) if *current == job) {
            return;
        }
        match result {
            Ok(identity) => {
                let cancelled = job.cancelled();
                self.panel = ProjectPanel::Clone(CloneStep::Cloned(ClonedRepository {
                    destination: job.args.destination,
                    identity,
                }));
                if cancelled {
                    self.error =
                        Some("Git finished before cancellation. You can open the folder or leave it on disk.".into());
                } else {
                    self.open_clone(state, effects);
                }
            }
            Err(error) => {
                let cancelled = job.cancellation_confirmed(&error);
                self.panel = ProjectPanel::Clone(CloneStep::Edit(job.args.remote));
                let field = if error.kind == ErrorKind::Conflict {
                    FocusTarget::ProjectName
                } else {
                    FocusTarget::ProjectRemote
                };
                if cancelled {
                    self.clone_notice = Some(error.message);
                } else {
                    self.refuse(error.message, field);
                }
                effects.push(AgentEffect::Focus(field));
            }
        }
    }

    pub(in crate::agent::controller) fn open_clone(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        let ProjectPanel::Clone(CloneStep::Cloned(checkout)) = &self.panel else {
            return;
        };
        if !self.clone_available(state) {
            if !state.connected() || !state.configured() {
                self.error = Some("Lever disconnected. Open the cloned folder when it reconnects.".into());
            }
            return;
        }
        self.saving = true;
        self.error = None;
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::OpenProject {
            path: checkout.destination.clone(),
            create: false,
            expected_identity: Some(checkout.identity.clone()),
        }));
    }
}

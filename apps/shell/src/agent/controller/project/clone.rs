use super::{
    AgentCommand, AgentEffect, AgentState, CloneJob, ClonePlan, CloneStep, FocusTarget, GitCloneArgs, ProjectFormState,
    ProjectPanel, check_folder_path, check_name, join_project_place,
};
use crowbar_actions::{
    ActionError,
    git::{CloneField, CloneRefusal, ClonedRepository, repository_name, validate_clone, validate_destination},
};
use crowbar_fs::new_folder::MAX_NAME_BYTES;
use crowbar_protocol::lever::DirectoryIdentity;
use std::path::{Component, Path, PathBuf};

fn suggestion(remote: &str) -> &str {
    repository_name(remote)
        .ok()
        .filter(|name| name.len() <= MAX_NAME_BYTES)
        .unwrap_or_default()
}

fn refused(field: CloneField, why: impl Into<String>) -> CloneRefusal {
    field.refuses(ActionError::invalid_input(why))
}

fn focus_target(field: CloneField) -> FocusTarget {
    match field {
        CloneField::Remote => FocusTarget::ProjectRemote,
        CloneField::Parent => FocusTarget::ProjectParent,
        CloneField::Name => FocusTarget::ProjectName,
    }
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
        self.clear_refusal();
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn check_clone(&self, args: &GitCloneArgs) -> Result<(), CloneRefusal> {
        validate_clone(args)?;
        if args.shell_request().is_none() {
            let longest = if args.remote.len() > args.destination.len() {
                CloneField::Remote
            } else {
                CloneField::Parent
            };
            let why = "The remote and destination are too long. Choose shorter paths.";
            return Err(refused(longest, why));
        }
        if self
            .saved
            .iter()
            .any(|p| p.primary == args.destination || p.folders.contains(&args.destination))
        {
            let why = "A project already uses this folder. Choose another destination.";
            return Err(refused(CloneField::Name, why));
        }
        Ok(())
    }

    pub(crate) fn clone_destination(&self) -> Result<String, CloneRefusal> {
        let parent = |why: String| refused(CloneField::Parent, why);
        check_folder_path(self.place.as_deref().unwrap_or_default()).map_err(parent)?;
        check_name(&self.name).map_err(|why| refused(CloneField::Name, why))?;
        let destination = if let Some(path) = self.folder.strip_prefix("~/") {
            let home = self
                .browse_home
                .as_deref()
                .ok_or_else(|| parent("Use an absolute path until Lever reports your home folder.".into()))?;
            format!("{}/{path}", home.trim_end_matches('/'))
        } else {
            self.folder.clone()
        };
        let written = Path::new(&destination).components();
        if written.clone().any(|part| part == Component::ParentDir) {
            return Err(parent("Enter the parent folder without “..”.".into()));
        }
        let destination = written.collect::<PathBuf>().to_string_lossy().into_owned();
        validate_destination(&destination)?;
        Ok(destination)
    }

    pub(crate) fn clone_request(&self) -> Result<GitCloneArgs, CloneRefusal> {
        let ProjectPanel::Clone(CloneStep::Edit(remote)) = &self.panel else {
            return Err(refused(CloneField::Remote, "Enter a Git remote."));
        };
        repository_name(remote).map_err(|error| CloneField::Remote.refuses(error))?;
        let args = GitCloneArgs {
            remote: remote.clone(),
            destination: self.clone_destination()?,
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
            Err(refusal) => self.refuse(refusal, effects),
        }
    }

    pub(in crate::agent::controller) fn refuse(&mut self, refusal: CloneRefusal, effects: &mut Vec<AgentEffect>) {
        self.error = Some(refusal.error.message);
        self.refused = Some(refusal.field);
        effects.push(AgentEffect::Focus(focus_target(refusal.field)));
    }

    pub(super) fn clear_refusal(&mut self) {
        self.error = None;
        self.refused = None;
    }

    pub(crate) fn refusal(&self, field: CloneField) -> Option<&str> {
        let editing = matches!(self.panel, ProjectPanel::Clone(CloneStep::Edit(_)));
        self.error.as_deref().filter(|_| editing && self.refused == Some(field))
    }

    pub(in crate::agent::controller) fn clone_checked(
        &mut self,
        request: u64,
        result: Result<ClonePlan, CloneRefusal>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if self.checking != Some(request) {
            return;
        }
        self.checking = None;
        match result.and_then(|plan| self.check_clone(&plan.args).map(|()| plan)) {
            Ok(plan) => {
                self.panel = ProjectPanel::Clone(CloneStep::Review(plan));
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            Err(refusal) => self.refuse(refusal, effects),
        }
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
        if let Err(refusal) = self.check_clone(&plan.args) {
            self.edit_clone(effects);
            self.refuse(refusal, effects);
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
        result: Result<DirectoryIdentity, CloneRefusal>,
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
            Err(refusal) => {
                let cancelled = job.cancellation_confirmed(&refusal);
                self.panel = ProjectPanel::Clone(CloneStep::Edit(job.args.remote));
                if cancelled {
                    self.clone_notice = Some(refusal.error.message);
                    effects.push(AgentEffect::Focus(focus_target(refusal.field)));
                } else {
                    self.refuse(refusal, effects);
                }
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

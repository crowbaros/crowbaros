use super::{ProjectError, copies};
use crowbar_protocol::lever::{
    CopyFolder, ProjectCopy, ProjectCopyLocation, ProjectIcon, ProjectInfo, ProjectScript, ProjectSetupTrust,
    ProjectStart, UpdateProject,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CopySetup {
    Review(String),
    Attempt {
        thread: String,
        run: String,
        action: String,
        result: Option<String>,
    },
    Task(String),
    Used,
    Removing(copies::removal::Removal),
    Removed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SetupGrant {
    script: String,
    command: String,
    source: CopyFolder,
    copy: String,
    destination: CopyFolder,
    branch: Option<String>,
}

impl SetupGrant {
    pub(crate) fn verified(&self) -> bool {
        copies::verify_destination(&self.source, &self.destination, self.branch.as_deref()).is_ok()
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct ActionProject {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) primary: CopyFolder,
    pub(crate) folders: Vec<CopyFolder>,
    pub(crate) pinned: bool,
    #[serde(skip)]
    pub(crate) icon: ProjectIcon,
    pub(crate) defaults: ProjectStart,
    pub(crate) workspace: String,
    pub(crate) scripts: Vec<ProjectScript>,
    pub(crate) grants: Vec<SetupGrant>,
}

fn invalid(reason: &str) -> ProjectError {
    ProjectError::Invalid(reason.to_owned())
}

impl ActionProject {
    pub(crate) fn revision(&self) -> Result<String, ProjectError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|_| ProjectError::Storage("Could not identify the project settings.".into()))?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub(crate) fn root(&self, script: &ProjectScript) -> Result<&CopyFolder, ProjectError> {
        match &script.folder {
            None => Ok(&self.primary),
            Some(path) => std::iter::once(&self.primary)
                .chain(&self.folders)
                .find(|folder| folder.path == *path)
                .ok_or_else(|| invalid("Choose a registered folder in this project.")),
        }
    }

    fn runs_in(&self, script: &ProjectScript, folder: &CopyFolder) -> bool {
        self.root(script).is_ok_and(|root| root == folder)
    }

    pub(crate) fn setup_in(&self, folder: &CopyFolder) -> Vec<String> {
        self.setup_commands(folder).into_iter().map(|(name, _)| name).collect()
    }

    pub(crate) fn setup_commands(&self, folder: &CopyFolder) -> Vec<(String, String)> {
        self.scripts
            .iter()
            .filter(|script| script.run_on_copy_create && self.runs_in(script, folder))
            .map(|script| (script.name.clone(), script.command.clone()))
            .collect()
    }

    pub(crate) fn script(&self, id: &str) -> Result<&ProjectScript, ProjectError> {
        self.scripts
            .iter()
            .find(|script| script.id == id)
            .ok_or_else(|| invalid("Choose an action listed for this project."))
    }

    pub(crate) fn trusted_setup(&self, script: &ProjectScript, copy: &ProjectCopy) -> bool {
        script.run_on_copy_create
            && copy.project == self.id
            && self.runs_in(script, &copy.source)
            && self.grants.iter().any(|grant| {
                grant.script == script.id
                    && grant.command == script.command
                    && grant.source == copy.source
                    && grant.copy == copy.id
                    && grant.destination == copy.working
                    && grant.branch.as_ref() == copy.git.as_ref().map(|git| &git.branch)
            })
    }

    pub(crate) fn edited(
        &self,
        change: &UpdateProject,
        mut find_copy: impl FnMut(&str) -> Result<ProjectCopy, ProjectError>,
    ) -> Result<Self, ProjectError> {
        let compare = change.trusted_setup.is_some()
            || change.defaults.is_some()
            || change.scripts.is_some() && !self.scripts.is_empty();
        if (compare || change.expected_revision.is_some())
            && change.expected_revision.as_deref() != Some(&self.revision()?)
        {
            return Err(ProjectError::Changed(
                "Read the latest project with list_projects and give its revision as expected_revision.",
            ));
        }
        let mut next = self.clone();
        if let Some(name) = &change.name {
            next.name.clone_from(name);
        }
        if let Some(pinned) = change.pinned {
            next.pinned = pinned;
        }
        if let Some(icon) = &change.icon {
            next.icon.clone_from(icon);
        }
        if let Some(defaults) = &change.defaults {
            next.defaults.clone_from(defaults);
        }
        if let Some(scripts) = &change.scripts {
            let mut ids = HashSet::new();
            for script in scripts {
                if !ids.insert(&script.id) {
                    return Err(invalid("Give each project action a different ID."));
                }
                self.root(script)?;
            }
            next.grants
                .retain(|grant| self.script(&grant.script).is_ok_and(|old| scripts.contains(old)));
            next.scripts.clone_from(scripts);
        }
        if let Some(trusted) = &change.trusted_setup {
            if change.scripts.is_some() {
                return Err(invalid(
                    "Save the actions first. Review each saved command and its copy before trusting it.",
                ));
            }
            let mut grants = Vec::new();
            for trust in trusted {
                let script = self.script(&trust.script_id)?;
                let copy = find_copy(&trust.copy_path)?;
                let source = self.root(script)?;
                if !script.run_on_copy_create
                    || script.command != trust.command
                    || copy.project != self.id
                    || copy.source != *source
                    || copy.working.path != trust.copy_path
                {
                    return Err(invalid(
                        "Check the exact setup command, project folder and managed copy.",
                    ));
                }
                let grant = SetupGrant {
                    script: script.id.clone(),
                    command: script.command.clone(),
                    source: source.clone(),
                    copy: copy.id,
                    destination: copy.working,
                    branch: copy.git.map(|git| git.branch),
                };
                if grants.contains(&grant) {
                    return Err(invalid("Choose each setup command and copy once."));
                }
                grants.push(grant);
            }
            next.grants = grants;
        }
        Ok(next)
    }

    pub(crate) fn trusted_destinations(&self) -> impl Iterator<Item = &CopyFolder> {
        self.grants.iter().map(|grant| &grant.destination)
    }

    pub(crate) fn inspect(
        self,
        count: usize,
        page: copies::CopyPage,
        person: bool,
    ) -> Result<ProjectInfo, ProjectError> {
        let revision = self.revision()?;
        let exists_on_disk = copies::verify(&self.primary).is_ok();
        let is_git_repo = exists_on_disk
            && Path::new(&self.primary.path)
                .join(".git")
                .symlink_metadata()
                .is_ok_and(|marker| marker.is_dir() || marker.is_file());
        let copies = page
            .copies
            .into_iter()
            .filter(|copy| {
                copy.project == self.id
                    && std::iter::once(&self.primary)
                        .chain(&self.folders)
                        .any(|folder| *folder == copy.source)
                    && copies::verify_launch(copy).is_ok()
            })
            .map(|copy| ProjectCopyLocation {
                id: copy.id,
                path: copy.working.path,
                folder: copy.source.path,
                branch: copy.git.map(|git| git.branch),
            })
            .collect();
        let trusted_setup = person.then(|| {
            self.grants
                .iter()
                .filter(|grant| {
                    self.script(&grant.script).is_ok_and(|script| {
                        script.run_on_copy_create
                            && script.command == grant.command
                            && self.runs_in(script, &grant.source)
                            && grant.verified()
                    })
                })
                .map(|grant| ProjectSetupTrust {
                    script_id: grant.script.clone(),
                    command: grant.command.clone(),
                    copy_path: grant.destination.path.clone(),
                })
                .collect()
        });
        Ok(ProjectInfo {
            id: self.id,
            revision,
            name: self.name,
            path: self.primary.path,
            folders: self.folders.into_iter().map(|folder| folder.path).collect(),
            pinned: self.pinned,
            defaults: self.defaults,
            default_workspace: self.workspace,
            scripts: self.scripts,
            trusted_setup,
            thread_count: count,
            exists_on_disk,
            is_git_repo,
            copies,
            copies_before: page.before,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProjectRow {
    pub(crate) project: ActionProject,
    pub(crate) count: usize,
    pub(crate) copies: copies::CopyPage,
}

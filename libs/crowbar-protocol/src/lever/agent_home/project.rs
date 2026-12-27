#[cfg(test)]
mod tests;

use crate::lever::{
    MAX_PROJECT_ACTION_COMMAND_BYTES, ProjectIcon, ProjectInfo, ProjectScript, ProjectStart, Switches, UpdateProject,
    is_valid_instance_id, is_valid_model_id,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectPreferences {
    name: String,
    icon: ProjectIcon,
    pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    #[serde(default, skip_serializing_if = "Switches::is_empty")]
    switches: Switches,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: String,
    name: String,
    command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
}

impl From<&Action> for ProjectScript {
    fn from(action: &Action) -> Self {
        Self {
            id: action.id.clone(),
            name: action.name.clone(),
            command: action.command.clone(),
            icon: action.icon.clone(),
            folder: None,
            run_on_copy_create: false,
        }
    }
}

fn label(text: &str) -> bool {
    UpdateProject::valid_name(text) && !text.contains(['/', '\\', '~', '@', '$'])
}

fn portable_word(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with('/')
        && !word.split('/').any(|part| part == "..")
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/' | b'+'))
}

fn reusable(command: &str) -> bool {
    command.trim() == command
        && !command.is_empty()
        && command.len() <= MAX_PROJECT_ACTION_COMMAND_BYTES
        && command.split(' ').all(|word| {
            let value = word.trim_start_matches('-').to_ascii_lowercase();
            portable_word(word)
                && !matches!(
                    value.as_str(),
                    "token"
                        | "secret"
                        | "password"
                        | "key"
                        | "api-key"
                        | "authorization"
                        | "credential"
                        | "credentials"
                )
                && !value.starts_with("sk-")
                && !value.starts_with("ghp_")
                && !value.starts_with("github_pat_")
        })
}

impl ProjectPreferences {
    pub fn read(text: &str) -> Result<Self, &'static str> {
        let preferences: Self = serde_json::from_str(text)
            .map_err(|_| "Use a project definition without folders, permissions, secrets or trust.")?;
        preferences.validate()?;
        Ok(preferences)
    }

    pub fn save(project: &ProjectInfo, icon: ProjectIcon, selected: &[String]) -> Result<Self, &'static str> {
        let actions = selected
            .iter()
            .map(|id| {
                let action = project
                    .scripts
                    .iter()
                    .find(|a| a.id == *id)
                    .ok_or("Choose a saved project action by its ID.")?;
                if action.folder.as_ref().is_some_and(|folder| folder != &project.path) {
                    return Err("Only actions in the primary folder can be reused on another machine.");
                }
                Ok(Action {
                    id: id.clone(),
                    name: action.name.clone(),
                    command: action.command.clone(),
                    icon: action.icon.clone(),
                })
            })
            .collect::<Result<_, _>>()?;
        let preferences = Self {
            name: project.name.clone(),
            pinned: project.pinned,
            icon,
            instance: project.defaults.instance.clone(),
            model: project.defaults.model.clone(),
            effort: project.defaults.effort.clone(),
            switches: project.defaults.switches.clone(),
            actions,
        };
        preferences.validate()?;
        Ok(preferences)
    }

    fn validate(&self) -> Result<(), &'static str> {
        if !label(&self.name)
            || matches!(self.icon, ProjectIcon::Other(_))
            || self.instance.as_deref().is_some_and(|id| !is_valid_instance_id(id))
            || self
                .model
                .as_deref()
                .is_some_and(|model| !is_valid_model_id(model) || !portable_word(model))
            || self.effort.as_deref().is_some_and(|value| !is_valid_instance_id(value))
            || self.switches.keys().any(|name| !is_valid_instance_id(name))
        {
            return Err("Choose a project name, icon and starting preferences without machine-specific paths.");
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        if self.actions.iter().any(|action| {
            !label(&action.id)
                || !ids.insert(&action.id)
                || !label(&action.name)
                || !names.insert(&action.name)
                || action.icon.as_deref().is_some_and(|icon| !label(icon))
                || !reusable(&action.command)
        }) || !ProjectScript::fit(&self.actions.iter().map(ProjectScript::from).collect::<Vec<_>>())
        {
            return Err(
                "Use unique action names and IDs. Save only simple commands with relative paths and no private arguments.",
            );
        }
        Ok(())
    }

    pub fn apply(&self, project: &ProjectInfo) -> Result<UpdateProject, &'static str> {
        self.validate()?;
        let mut scripts = project.scripts.clone();
        for action in self.actions.iter().map(ProjectScript::from) {
            if scripts
                .iter()
                .any(|s| (s.id == action.id || s.name == action.name) && s != &action)
            {
                return Err("An action with this name or ID already exists here. Review the two commands first.");
            }
            if !scripts.contains(&action) {
                scripts.push(action);
            }
        }
        let defaults = ProjectStart {
            instance: self.instance.clone().or_else(|| project.defaults.instance.clone()),
            model: self.model.clone().or_else(|| project.defaults.model.clone()),
            effort: self.effort.clone().or_else(|| project.defaults.effort.clone()),
            switches: project
                .defaults
                .switches
                .iter()
                .chain(&self.switches)
                .map(|(key, value)| (key.clone(), *value))
                .collect(),
            mode: project.defaults.mode.clone(),
        };
        if project.defaults.mode.is_some() && defaults.instance != project.defaults.instance {
            return Err("Choose the harness and its access on this machine before applying these preferences.");
        }
        Ok(UpdateProject {
            project: project.id.clone(),
            expected_revision: Some(project.revision.clone()),
            name: Some(self.name.clone()),
            pinned: Some(self.pinned),
            icon: Some(self.icon.clone()),
            defaults: (defaults != project.defaults).then_some(defaults),
            scripts: (scripts != project.scripts).then_some(scripts),
            trusted_setup: None,
        })
    }
}

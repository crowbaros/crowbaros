use super::{
    Assignment, DelegateAccess, DelegateTarget, MAX_ACTIVE_DELEGATES, MemberTarget, RoleOffer, TeamMember, TeamOffer,
    TurnDelegate, resolve_delegate_target, target_display, valid_token,
};
use crate::lever::{
    DefinitionPath, DelegateModel, DelegateStatus, full_mode_name, is_definition_revision, is_known_mode,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDelegates {
    pub revision: Option<String>,
    pub roles: BTreeMap<String, Vec<RoleOffer>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<TeamOffer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Teammate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Teammate {
    pub team: Option<String>,
    pub role: String,
    pub child: String,
    pub task: String,
    #[serde(default)]
    pub messages: bool,
    pub access: DelegateAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub target: MemberTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_source: Option<DefinitionPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_blob: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub messages: bool,
    pub members: Vec<SavedMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedMember {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<DefinitionPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    pub target: MemberTarget,
    pub access: DelegateAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_child: Option<String>,
}

impl SavedMember {
    pub fn access_label(&self) -> String {
        self.mode
            .as_deref()
            .map_or_else(|| self.access.label().to_owned(), full_mode_name)
    }

    pub fn matches(&self, assignment: &Assignment) -> bool {
        assignment.role.as_ref() == Some(&self.role)
            && self
                .target
                .matches(&assignment.instance, &assignment.model, &assignment.effort)
            && assignment.access.is_none_or(|access| access == self.access)
            && assignment.continue_child == self.continue_child
    }

    pub fn label(&self) -> String {
        let returning = if self.continue_child.is_some() {
            "Return to "
        } else {
            ""
        };
        format!(
            "{returning}{} · {} · {} · {}",
            self.role, self.target.instance, self.target.model, self.target.effort
        )
    }
}

fn valid_file(source: Option<&DefinitionPath>, blob: Option<&str>) -> bool {
    match (source, blob) {
        (None, None) => true,
        (Some(_), Some(id)) => is_definition_revision(id),
        _ => false,
    }
}

impl SavedChoice {
    pub fn is_valid(&self) -> bool {
        if self.team.is_none() && (self.members.len() != 1 || self.team_source.is_some())
            || !(1..=MAX_ACTIVE_DELEGATES).contains(&self.members.len())
            || self
                .team
                .as_ref()
                .is_some_and(|team| DefinitionPath::try_from(format!("global/teams/{team}.json")).is_err())
            || !valid_file(self.team_source.as_ref(), self.team_blob.as_deref())
            || self.messages && self.members.iter().any(|member| member.continue_child.is_none())
        {
            return false;
        }
        let mut seen = BTreeSet::new();
        self.members.iter().all(|member| {
            seen.insert(&member.role)
                && DefinitionPath::try_from(format!("global/roles/{}.md", member.role)).is_ok()
                && valid_file(member.source.as_ref(), member.blob.as_deref())
                && valid_token(&member.target.instance)
                && valid_token(&member.target.model)
                && valid_token(&member.target.effort)
                && member.continue_child.as_deref().is_none_or(valid_token)
                && match member.mode.as_deref() {
                    Some(mode) => !member.access.limited() && is_known_mode(mode),
                    None => member.continue_child.is_none() || member.access.limited(),
                }
        })
    }

    pub fn label(&self) -> String {
        match &self.team {
            Some(team) => format!(
                "Team {team} · {}",
                self.members
                    .iter()
                    .map(|member| member.role.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => self.members.first().map_or_else(
                || "Choose a role".into(),
                |member| {
                    if member.continue_child.is_some() {
                        format!("{} · {}", member.label(), member.access_label())
                    } else {
                        format!("Role {}", member.label())
                    }
                },
            ),
        }
    }

    pub fn details(&self) -> String {
        let mut lines = Vec::new();
        if let Some(team) = &self.team {
            let source = self
                .team_source
                .as_ref()
                .map_or_else(|| "CrowbarOS example".into(), ToString::to_string);
            lines.push(format!("Team {team} · {source}"));
        }
        if self.messages {
            lines.push("This teammate can exchange messages with this thread.".into());
        }
        for member in &self.members {
            let source = member
                .source
                .as_ref()
                .map_or_else(|| "CrowbarOS example".into(), ToString::to_string);
            lines.push(format!("{} · {} · {source}", member.label(), member.access_label()));
        }
        lines.join("\n")
    }
}

impl SavedDelegates {
    pub fn role(&self, instance: &str, name: &str) -> Option<&RoleOffer> {
        self.roles.get(instance)?.iter().find(|role| role.name == name)
    }

    pub fn check_role(
        &self,
        role: &str,
        choice: &MemberTarget,
        access: DelegateAccess,
        return_mode: Option<&str>,
        targets: &[DelegateTarget],
    ) -> Result<(), String> {
        let offer = self
            .role(&choice.instance, role)
            .ok_or_else(|| format!("Role {role} is unavailable here."))?;
        if let Some(reason) = &offer.problem {
            return Err(reason.clone());
        }
        if return_mode.is_none() {
            resolve_delegate_target(targets, &choice.request(access))?;
        }
        let mode = return_mode
            .or_else(|| {
                targets
                    .iter()
                    .find(|target| target.instance == choice.instance)
                    .and_then(|target| target.mode.as_deref())
            })
            .unwrap_or_default();
        if let Some(reason) = offer.requires.refusal(access, mode) {
            return Err(format!("{role}. {reason}"));
        }
        Ok(())
    }

    pub fn member_problem(&self, member: &TeamMember, targets: &[DelegateTarget]) -> Option<String> {
        let mut problem = None;
        for target in targets {
            if member
                .target
                .as_ref()
                .is_some_and(|chosen| chosen.instance != target.instance)
            {
                continue;
            }
            let Some(role) = self.role(&target.instance, &member.role) else {
                continue;
            };
            if let Some(reason) = &role.problem {
                problem = Some(reason.clone());
                continue;
            }
            let offered = |access: DelegateAccess, models: &[DelegateModel]| {
                role.requires
                    .refusal(access, target.mode.as_deref().unwrap_or_default())
                    .is_none()
                    && models.iter().any(|model| {
                        model.efforts.as_ref().is_some_and(|levels| {
                            levels.iter().any(|effort| {
                                member
                                    .target
                                    .as_ref()
                                    .is_none_or(|chosen| chosen.matches(&target.instance, &model.id, effort))
                            })
                        })
                    })
            };
            if target.status == DelegateStatus::Available
                && target.access.is_some_and(|access| offered(access, &target.models))
                || target.read_only.as_ref().is_some_and(|reader| {
                    reader.status == DelegateStatus::Available
                        && reader.access.iter().any(|&access| offered(access, &reader.models))
                })
            {
                return None;
            }
            problem = Some(if target.status != DelegateStatus::Available {
                target.reason().to_owned()
            } else {
                target
                    .access
                    .and_then(|access| {
                        role.requires
                            .refusal(access, target.mode.as_deref().unwrap_or_default())
                    })
                    .unwrap_or("Check the available Models and efforts for this folder.")
                    .to_owned()
            });
        }
        let reason = problem.unwrap_or_else(|| "Choose an available role and harness.".into());
        Some(format!("{} is unavailable. {reason}", member.role))
    }

    pub fn resolve_choice(&self, choice: &SavedChoice, targets: &[DelegateTarget]) -> Result<TurnDelegate, String> {
        let changed = "The saved role or team changed. Choose it again.";
        if !choice.is_valid() {
            return Err(changed.into());
        }
        if let Some(name) = &choice.team {
            let team = self.teams.iter().find(|team| &team.name == name).ok_or(changed)?;
            if let Some(reason) = &team.problem {
                return Err(reason.clone());
            }
            if team.source.as_ref().map(|source| &source.selected) != choice.team_source.as_ref()
                || team.blob != choice.team_blob
                || team.members.len() != choice.members.len()
                || team.members.iter().zip(&choice.members).any(|(spec, pick)| {
                    spec.role != pick.role || spec.target.as_ref().is_some_and(|target| target != &pick.target)
                })
            {
                return Err(changed.into());
            }
        }
        for pick in &choice.members {
            if pick.continue_child.is_none()
                && let Some(mode) = &pick.mode
                && !targets
                    .iter()
                    .any(|target| target.instance == pick.target.instance && target.mode.as_ref() == Some(mode))
            {
                return Err(format!("The access for {} changed. Choose the role again.", pick.role));
            }
            let return_mode = pick.continue_child.as_ref().and(pick.mode.as_deref());
            self.check_role(&pick.role, &pick.target, pick.access, return_mode, targets)?;
            let role = self.role(&pick.target.instance, &pick.role).ok_or(changed)?;
            if role.source.as_ref().map(|source| &source.selected) != pick.source.as_ref() || role.blob != pick.blob {
                return Err(changed.into());
            }
            if let Some(child) = &pick.continue_child
                && !self.members.iter().any(|member| {
                    member.role == pick.role
                        && member.target == pick.target
                        && member.access == pick.access
                        && member.mode == pick.mode
                        && member.messages == choice.messages
                        && &member.child == child
                        && (choice.team.is_none() || member.team == choice.team)
                })
            {
                return Err(format!(
                    "{} can’t return to this thread. Start fresh or check the teammate again.",
                    pick.role
                ));
            }
        }
        let first = choice.members.first().ok_or(changed)?;
        let target = targets
            .iter()
            .find(|target| target.instance == first.target.instance)
            .ok_or(changed)?;
        Ok(TurnDelegate {
            saved: Some(Box::new(choice.clone())),
            access: first.access,
            instance: first.target.instance.clone(),
            name: target_display(target).to_owned(),
            model: first.target.model.clone(),
            effort: first.target.effort.clone(),
        })
    }
}

use super::{DelegateAccess, DelegateTarget, MAX_ACTIVE_DELEGATES, valid_token};
use crate::lever::{Assignment, DefinitionPath, MemberTarget, SavedDelegates};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_source: Option<DefinitionPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub members: Vec<SavedMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedMember {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<DefinitionPath>,
    pub target: MemberTarget,
    pub access: DelegateAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_child: Option<String>,
}

impl SavedMember {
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

impl SavedChoice {
    pub fn is_valid(&self) -> bool {
        if self.team.is_none() && (self.members.len() != 1 || self.team_source.is_some())
            || !(1..=MAX_ACTIVE_DELEGATES).contains(&self.members.len())
            || self
                .team
                .as_ref()
                .is_some_and(|team| DefinitionPath::try_from(format!("global/teams/{team}.json")).is_err())
            || self
                .revision
                .as_ref()
                .is_some_and(|id| id.len() != 40 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return false;
        }
        let mut seen = BTreeSet::new();
        self.members.iter().all(|member| {
            seen.insert(&member.role)
                && DefinitionPath::try_from(format!("global/roles/{}.md", member.role)).is_ok()
                && valid_token(&member.target.instance)
                && valid_token(&member.target.model)
                && valid_token(&member.target.effort)
                && member.continue_child.as_deref().is_none_or(valid_token)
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
                        member.label()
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
        for member in &self.members {
            let source = member
                .source
                .as_ref()
                .map_or_else(|| "CrowbarOS example".into(), ToString::to_string);
            lines.push(format!("{} · {} · {source}", member.label(), member.access.label()));
        }
        lines.join("\n")
    }

    pub fn personal(&self) -> bool {
        self.team_source.is_some() || self.members.iter().any(|member| member.source.is_some())
    }
}

impl SavedDelegates {
    pub fn check_choice(&self, choice: &SavedChoice, targets: &[DelegateTarget]) -> Result<(), String> {
        let changed = "The saved role or team changed. Choose it again.";
        if !choice.is_valid() || choice.revision.as_ref() != self.revision.as_ref().filter(|_| choice.personal()) {
            return Err(changed.into());
        }
        if let Some(name) = &choice.team {
            let team = self.teams.iter().find(|team| &team.name == name).ok_or(changed)?;
            if let Some(reason) = &team.problem {
                return Err(reason.clone());
            }
            if team.source.as_ref().map(|source| &source.selected) != choice.team_source.as_ref()
                || team.members.len() != choice.members.len()
                || team.members.iter().zip(&choice.members).any(|(spec, pick)| {
                    spec.role != pick.role || spec.target.as_ref().is_some_and(|target| target != &pick.target)
                })
            {
                return Err(changed.into());
            }
        }
        for pick in &choice.members {
            self.check_role(&pick.role, &pick.target, pick.access, targets)?;
            let source = self
                .role(&pick.target.instance, &pick.role)
                .and_then(|role| role.source.as_ref())
                .map(|source| &source.selected);
            if source != pick.source.as_ref() {
                return Err(changed.into());
            }
            if let Some(child) = &pick.continue_child
                && !self.members.iter().any(|member| {
                    member.role == pick.role
                        && member.target == pick.target
                        && member.access == pick.access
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
        Ok(())
    }
}

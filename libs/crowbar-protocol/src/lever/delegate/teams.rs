use super::{Assignment, DelegateAccess, MAX_ACTIVE_DELEGATES, SendDelegate};
use crate::lever::serde_helpers::condition;
use crate::lever::{DefinitionPath, ResolvedDefinition, is_valid_instance_id, is_valid_model_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const TEAM_EXAMPLES: &[(&str, &str)] = &[(
    "second-look",
    r#"{
  "members": [
    {"role": "researcher"},
    {"role": "reviewer"}
  ]
}"#,
)];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamDefinition {
    pub members: Vec<TeamMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamMember {
    pub role: String,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub target: Option<MemberTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberTarget {
    pub instance: String,
    pub model: String,
    pub effort: String,
}

impl MemberTarget {
    pub fn request(&self, access: DelegateAccess) -> SendDelegate {
        SendDelegate::Exact {
            access,
            instance: self.instance.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
        }
    }

    pub fn matches(&self, instance: &str, model: &str, effort: &str) -> bool {
        self.instance == instance && self.model == model && self.effort == effort
    }
}

impl TeamDefinition {
    pub fn read(text: &str) -> Result<Self, &'static str> {
        let definition: Self = serde_json::from_str(text).map_err(|_| {
            "Use a JSON object with members. Give each a role and, optionally, a target with instance, model and effort."
        })?;
        if !(1..=MAX_ACTIVE_DELEGATES).contains(&definition.members.len()) {
            return Err("Give a team one to three members.");
        }
        let mut names = BTreeSet::new();
        for member in &definition.members {
            DefinitionPath::try_from(format!("global/roles/{}.md", member.role))?;
            if !names.insert(&member.role) {
                return Err("Use each role once in a team.");
            }
            if let Some(target) = &member.target
                && (!is_valid_instance_id(&target.instance)
                    || !is_valid_model_id(&target.model)
                    || target.model.len() > 512
                    || target.effort.is_empty()
                    || target.effort.trim() != target.effort
                    || target.effort.len() > 64
                    || target.effort.contains(char::is_control))
            {
                return Err("Choose a complete harness, Model and effort, or leave out the target.");
            }
        }
        Ok(definition)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamOffer {
    pub name: String,
    pub source: Option<ResolvedDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    pub members: Vec<TeamMember>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl TeamOffer {
    pub fn source_label(&self) -> String {
        self.source
            .as_ref()
            .map_or_else(|| "CrowbarOS example".into(), |source| source.selected.to_string())
    }

    pub fn check_assignments(&self, assignments: &[Assignment]) -> Result<(), String> {
        if let Some(reason) = &self.problem {
            return Err(format!("Check {}. {reason}", self.source_label()));
        }
        if self.members.len() != assignments.len() {
            return Err(format!("Give every member of {} one assignment in order.", self.name));
        }
        for (member, assignment) in self.members.iter().zip(assignments) {
            if assignment.role.as_ref() != Some(&member.role) {
                return Err(format!(
                    "Team {} needs {} here. Check the order of its members.",
                    self.name, member.role
                ));
            }
            if let Some(target) = &member.target
                && !target.matches(&assignment.instance, &assignment.model, &assignment.effort)
            {
                return Err(format!(
                    "Team {} specifies a different harness, Model or effort for {}. Check the team or revise it in Lever Settings.",
                    self.name, member.role
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_team_holds_only_distinct_roles_and_optional_complete_choices() {
        for &(_, text) in TEAM_EXAMPLES {
            let team = TeamDefinition::read(text).unwrap();
            assert!(team.members.iter().all(|member| member.target.is_none()));
            assert_eq!(TeamDefinition::read(&serde_json::to_string(&team).unwrap()), Ok(team));
        }
        let valid = json!({"role":"reviewer","target":{"instance":"local","model":"one","effort":"high"}});
        assert!(TeamDefinition::read(&json!({"members":[valid]}).to_string()).is_ok());
        for members in [
            json!([]),
            json!([valid, valid]),
            json!([{"role":"one"},{"role":"two"},{"role":"three"},{"role":"four"}]),
            json!([{"role":"../other"}]),
            json!([{"role":"reviewer","access":"parent"}]),
            json!([{"role":"reviewer","thread":"earlier"}]),
            json!([{"role":"reviewer","target":null}]),
            json!([{"role":"reviewer","target":{"model":"one"}}]),
            json!([{"role":"reviewer","target":{"instance":"local","model":"one","effort":"high","mode":"plan"}}]),
        ] {
            assert!(
                TeamDefinition::read(&json!({"members":members}).to_string()).is_err(),
                "{members}"
            );
        }
    }
}

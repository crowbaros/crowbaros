use crate::lever::{DelegateAccess, ResolvedDefinition, mode_can_write};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const ROLE_EXAMPLES: &[(&str, &str)] = &[
    (
        "researcher",
        "Find evidence for the question. Cite the sources and say what is still uncertain.",
    ),
    (
        "implementer",
        "Requires: edits\n\nMake the requested change and check the result. Preserve unrelated work.",
    ),
    (
        "reviewer",
        "Review the work against the request. Report concrete problems with evidence and say what you could not check.",
    ),
    (
        "tester",
        "Requires: commands\n\nExercise the requested behavior. Report the checks, results and any steps to reproduce a failure.",
    ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoleRequirement {
    #[default]
    None,
    Commands,
    Edits,
}

impl RoleRequirement {
    pub fn read(text: &str) -> Result<Self, &'static str> {
        let mut lines = text.lines();
        let first = lines.next().unwrap_or_default();
        if text.trim().is_empty() {
            return Err("Give the role instructions for one assignment.");
        }
        let Some(value) = first.strip_prefix("Requires:") else {
            return Ok(Self::None);
        };
        if lines.all(|line| line.trim().is_empty()) {
            return Err("Write the role instructions below its requirement.");
        }
        match value.trim() {
            "commands" => Ok(Self::Commands),
            "edits" => Ok(Self::Edits),
            _ => Err("Start with Requires: edits or Requires: commands, or leave that line out."),
        }
    }

    pub fn refusal(self, access: DelegateAccess, mode: &str) -> Option<&'static str> {
        match self {
            Self::Edits if access.limited() || !mode_can_write(mode) => {
                Some("This role needs to edit files. Choose a delegate that can edit here.")
            }
            Self::Commands
                if !access.runs_commands() && !(access == DelegateAccess::Parent && mode_can_write(mode)) =>
            {
                Some("This role needs to run commands. Choose a delegate that can run them here.")
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDelegates {
    pub revision: Option<String>,
    pub roles: BTreeMap<String, Vec<RoleOffer>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<super::TeamOffer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Teammate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Teammate {
    pub team: Option<String>,
    pub role: String,
    pub child: String,
    pub task: String,
    pub access: DelegateAccess,
    pub target: super::MemberTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleOffer {
    pub name: String,
    pub source: Option<ResolvedDefinition>,
    pub requires: RoleRequirement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl RoleOffer {
    pub fn source_label(&self) -> String {
        self.source
            .as_ref()
            .map_or_else(|| "CrowbarOS example".into(), |source| source.selected.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRole {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_source: Option<ResolvedDefinition>,
    #[serde(flatten)]
    pub role: RoleOffer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub supplied: Option<bool>,
}

impl TaskRole {
    pub fn description(&self) -> String {
        let status = match self.supplied {
            Some(true) => "Supplied · Use unknown",
            Some(false) => "Not supplied",
            None => "Delivery unconfirmed · Use unknown",
        };
        let team = self.team.as_ref().map_or_default(|team| format!("Team {team} · "));
        format!(
            "{team}Role {} · {} · {status}",
            self.role.name,
            self.role.source_label()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_requirement_can_only_rule_out_work() {
        for access in DelegateAccess::ALL {
            for mode in ["full-access", "plan", "read-only+never", "unknown"] {
                assert_eq!(RoleRequirement::None.refusal(access, mode), None);
                assert_eq!(
                    RoleRequirement::Edits.refusal(access, mode).is_none(),
                    access == DelegateAccess::Parent && mode == "full-access"
                );
                assert_eq!(
                    RoleRequirement::Commands.refusal(access, mode).is_none(),
                    access.runs_commands() || (access == DelegateAccess::Parent && mode == "full-access")
                );
            }
        }
        for (_, text) in ROLE_EXAMPLES {
            RoleRequirement::read(text).unwrap();
        }
        for bad in ["Requires: root\nWrite", "Requires: commands\n  ", ""] {
            assert!(RoleRequirement::read(bad).is_err());
        }
    }
}

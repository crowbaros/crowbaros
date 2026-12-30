use crate::lever::{DelegateAccess, ResolvedDefinition, mode_can_write};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write;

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

fn definition_detail(source: Option<&ResolvedDefinition>) -> String {
    let Some(source) = source else {
        return "CrowbarOS example".into();
    };
    let mut description = source.selected.to_string();
    for other in &source.shadowed {
        let label = if other.conflict { "Overrides" } else { "Same as" };
        let _ = write!(description, " · {label} {}", other.path);
    }
    description
}

impl RoleOffer {
    pub fn details(&self) -> String {
        let mut details = definition_detail(self.source.as_ref());
        match self.requires {
            RoleRequirement::Commands => details.push_str(" · Needs commands"),
            RoleRequirement::Edits => details.push_str(" · Needs edits"),
            RoleRequirement::None => {}
        }
        if let Some(problem) = &self.problem {
            let _ = write!(details, " · {problem}");
        }
        details
    }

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
        let mut text = format!("Role {} · {status} · {}", self.role.name, self.role.details());
        if let Some(team) = &self.team {
            let _ = write!(
                text,
                " · Team {team} · {}",
                definition_detail(self.team_source.as_ref())
            );
        }
        if let Some(revision) = &self.revision
            && let Some(short) = revision.get(..9)
        {
            let _ = write!(text, " · Revision {short}");
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_distinguishes_the_supplied_definition_from_duplicates_and_overrides() {
        let mut task: TaskRole = serde_json::from_value(serde_json::json!({
            "name":"tester", "requires":"commands", "revision":"b".repeat(40),
            "source":{"selected":"project/p/roles/tester.md","shadowed":[
                {"path":"harness/h/roles/tester.md","conflict":true},
                {"path":"global/roles/tester.md","conflict":false}
            ]},
            "team":"check", "team_source":{"selected":"machine/m/teams/check.json","shadowed":[]}
        }))
        .unwrap();
        for (supplied, status) in [
            (None, "Delivery unconfirmed · Use unknown"),
            (Some(false), "Not supplied"),
            (Some(true), "Supplied · Use unknown"),
        ] {
            task.supplied = supplied;
            let detail = task.description();
            for part in [
                status,
                "project/p/roles/tester.md",
                "Overrides harness/h/roles/tester.md",
                "Same as global/roles/tester.md",
                "Needs commands",
                "Team check · machine/m/teams/check.json",
                "Revision bbbbbbbbb",
            ] {
                assert!(detail.contains(part), "{detail}");
            }
        }
    }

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

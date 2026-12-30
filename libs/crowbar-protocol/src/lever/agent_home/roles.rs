use crate::lever::{DelegateAccess, mode_can_write};
use serde::{Deserialize, Serialize};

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

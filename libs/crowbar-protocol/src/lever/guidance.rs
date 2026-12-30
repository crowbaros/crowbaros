use super::DefinitionPath;
use serde::{Deserialize, Serialize};

/// The most one session is given, with the headings Lever adds.
pub const MAX_SESSION_INSTRUCTION_BYTES: usize = 128 * 1024;

/// Whose guidance to inspect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GuidanceTarget {
    Thread(String),
    Project(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstructionState {
    Applies,
    /// A more specific file has the same name.
    Replaced,
    /// The more specific files already fill the limit.
    TooLong,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionSource {
    pub path: DefinitionPath,
    pub state: InstructionState,
}

/// The person's instructions for one session, from general to specific.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInstructions {
    /// The saved revision of the Agent's home they were read at.
    pub revision: Option<String>,
    pub sources: Vec<InstructionSource>,
    /// Why the harness gets none of them. For a started session, `sources`
    /// then names what its history still holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withheld: Option<String>,
}

/// What a thread's latest session was given when it started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedInstructions {
    #[serde(flatten)]
    pub given: SessionInstructions,
    /// The next session would be given something else.
    pub changed: bool,
}

/// A guidance file in the working folder or a folder above it, up to the
/// project's. Above that, only a file the harness reads itself is listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryGuidance {
    pub path: String,
    /// The harness is known to read this file itself.
    pub read_by_harness: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillState {
    Available,
    /// The person's own entry has this name.
    Personal,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuidanceSkill {
    pub name: String,
    pub description: String,
    pub state: SkillState,
}

/// The skills and tools Lever makes available to one thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadCapabilities {
    pub skills: Vec<GuidanceSkill>,
    pub tools: Vec<String>,
    /// What is unavailable and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unavailable: Vec<String>,
}

/// What applies to a thread's next session on one harness instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessGuidance {
    pub instance: String,
    pub name: String,
    pub instructions: SessionInstructions,
    pub repository: Vec<RepositoryGuidance>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guidance {
    #[serde(flatten)]
    pub target: GuidanceTarget,
    /// The thread's harness, or each enabled one for a project.
    pub harnesses: Vec<HarnessGuidance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<StartedInstructions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<ThreadCapabilities>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lever::{ClientRequest, ErrorCode, Reply};
    use serde_json::json;

    #[test]
    fn a_target_names_one_thread_or_one_project() {
        for (target, wire) in [
            (
                GuidanceTarget::Thread("t-a".into()),
                json!({"op":"guidance","thread":"t-a"}),
            ),
            (
                GuidanceTarget::Project("p-a".into()),
                json!({"op":"guidance","project":"p-a"}),
            ),
        ] {
            let request = ClientRequest::Guidance(target.clone());
            assert_eq!(serde_json::to_value(&request).unwrap(), wire);
            assert_eq!(serde_json::from_value::<ClientRequest>(wire).unwrap(), request);
            let refused = Reply::GuidanceRefused {
                target: target.clone(),
                code: ErrorCode::Working,
                message: "Try again.".into(),
            };
            let sent = serde_json::to_value(&refused).unwrap();
            assert_eq!(serde_json::from_value::<Reply>(sent).unwrap(), refused);
            let reply = Reply::Guidance(Guidance {
                target,
                harnesses: Vec::new(),
                started: Some(StartedInstructions {
                    given: SessionInstructions::default(),
                    changed: true,
                }),
                capabilities: None,
            });
            let sent = serde_json::to_value(&reply).unwrap();
            assert_eq!(serde_json::from_value::<Reply>(sent).unwrap(), reply);
        }
        for wire in [
            json!({"op":"guidance"}),
            json!({"op":"guidance","folder":"/work"}),
            json!({"op":"guidance","thread":"t-a","project":"p-a"}),
        ] {
            assert!(serde_json::from_value::<ClientRequest>(wire).is_err());
        }
    }
}

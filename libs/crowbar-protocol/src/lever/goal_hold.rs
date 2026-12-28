use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GoalHold {
    Ended,
    Access,
    Folder,
    Declined,
    Interrupted,
    Limit,
    Retries,
    Message,
    Note,
    #[serde(other)]
    Other,
}

impl GoalHold {
    pub fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "goal" => Self::Ended,
            "goal-access" => Self::Access,
            "goal-folder" => Self::Folder,
            "goal-denied" => Self::Declined,
            "goal-interrupted" => Self::Interrupted,
            "goal-limit" => Self::Limit,
            "goal-retries" => Self::Retries,
            "goal-message" => Self::Message,
            "goal-note" => Self::Note,
            _ => return None,
        })
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Ended => "The goal’s earlier instructions ended. Check the current goal before starting new work.",
            Self::Access => {
                "Access or the harness changed. Check the current choices and send a new message for this goal."
            }
            Self::Folder => "Lever cannot verify the original folder or copy. Check the files before continuing.",
            Self::Declined => "You declined a request. Review the remaining work before sending a new message.",
            Self::Interrupted => "Work was interrupted. Check what took effect before sending a new message.",
            Self::Limit => {
                "This goal reached its limit for automatic turns. Review the results and send a new message to continue."
            }
            Self::Retries => {
                "Lever could not start the turn after three checks. Check the folder and access before continuing."
            }
            Self::Message => "A newer message is waiting. Review this result with the latest instructions.",
            Self::Note => {
                "Lever cannot verify a project note used for this work. Check the sources and send a new message to continue."
            }
            Self::Other => "Check the goal before returning these results.",
        }
    }
}

pub fn goal_hold_reason(held: &str) -> Option<&'static str> {
    GoalHold::from_code(held).map(GoalHold::reason)
}

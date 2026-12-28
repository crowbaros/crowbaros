use super::super::words::on_one_line;
use super::super::{ForkMessage, ForkPoint, GoalContinuationState, message_link};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

/// A dependency and the turn that received it, if claimed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalContinuation {
    pub revision: u64,
    pub thread: String,
    pub source_turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_turn: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    pub state: GoalContinuationState,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<String>,
    pub folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
}

impl GoalContinuation {
    pub fn link(&self) -> Option<String> {
        message_link(
            &self.thread,
            ForkPoint {
                turn: self.return_turn.unwrap_or(self.source_turn),
                message: ForkMessage::Message,
            },
        )
    }

    pub fn label(&self) -> String {
        let state = match self.state {
            GoalContinuationState::Waiting => "Waiting",
            GoalContinuationState::Pending => "Pending",
            GoalContinuationState::Held => "Held",
            GoalContinuationState::Blocked => "Blocked",
            GoalContinuationState::Returned => "Returned",
            GoalContinuationState::Other(_) => "Check this work",
        };
        let mut text = format!("{state} · {}", on_one_line(&self.reason));
        if let Some(plan) = &self.plan {
            text.push_str("\nAgent’s plan · ");
            text.push_str(&on_one_line(plan));
        }
        if let Some(observed) = &self.observed {
            text.push_str("\nObserved · ");
            text.push_str(&on_one_line(observed));
        }
        let _ = write!(text, "\nRevision {} · Turn {} · ", self.revision, self.source_turn);
        if let Some(copy) = &self.copy {
            let _ = write!(text, "Copy {} · ", on_one_line(copy));
        }
        text.push_str(&on_one_line(&self.folder));
        text
    }
}

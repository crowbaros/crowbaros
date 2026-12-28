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

pub fn goal_hold_reason(held: &str) -> Option<&'static str> {
    Some(match held {
        "goal" => "The goal’s earlier instructions ended. Check the current goal before starting new work.",
        "goal-access" => {
            "Access or the harness changed. Check the current choices and send a new message for this goal."
        }
        "goal-folder" => "Lever cannot verify the original folder or copy. Check the files before continuing.",
        "goal-denied" => "You declined a request. Review the remaining work before sending a new message.",
        "goal-interrupted" => "Work was interrupted. Check what took effect before sending a new message.",
        "goal-limit" => {
            "This goal reached its limit for automatic turns. Review the results and send a new message to continue."
        }
        "goal-retries" => {
            "Lever could not start the turn after three checks. Check the folder and access before continuing."
        }
        "goal-message" => "A newer message is waiting. Review this result with the latest instructions.",
        _ => return None,
    })
}

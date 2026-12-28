use super::{GoalDesktopAsk, GoalRevision, GoalStatus};
use crate::lever::{ForkMessage, ForkPoint, RequestLink};
use serde::{Deserialize, Serialize};

/// A surface-only read. Lever rechecks the goal and returns a saved history source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenGoalSource {
    pub version: u8,
    pub request: u64,
    pub project: String,
    pub thread: String,
    pub goal: String,
    pub revision: u64,
    pub link: GoalLink,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalLink {
    pub thread: String,
    pub turn: u64,
    pub target: GoalDestination,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum GoalDestination {
    Source,
    Instruction,
    Route { index: usize, history: bool },
    Continuation { id: String, wait: bool, history: bool },
    Work,
    Evidence { index: usize },
    Decision { id: String },
    Message,
    Result { reply: bool },
    Task { id: String },
    Request { id: String, share: bool },
    DesktopAsk { id: String },
    Changes,
    Check { id: String },
    Wait { id: String },
}

impl GoalLink {
    pub fn for_desktop_ask(ask: &GoalDesktopAsk) -> Self {
        Self {
            thread: ask.thread.clone(),
            turn: ask.turn,
            target: GoalDestination::DesktopAsk { id: ask.id.clone() },
        }
    }

    pub fn for_request(request: &RequestLink) -> Self {
        Self {
            thread: request.thread.clone(),
            turn: request.turn,
            target: GoalDestination::Request {
                id: request.request.clone(),
                share: request.share,
            },
        }
    }

    pub fn request(&self) -> Option<RequestLink> {
        let GoalDestination::Request { id, share } = &self.target else {
            return None;
        };
        Some(RequestLink {
            thread: self.thread.clone(),
            turn: self.turn,
            request: id.clone(),
            share: *share,
        })
    }

    pub fn point(&self) -> ForkPoint {
        let message = match self.target {
            GoalDestination::Result { reply: true } => ForkMessage::Reply,
            _ => ForkMessage::Message,
        };
        ForkPoint {
            turn: self.turn,
            message,
        }
    }

    /// Match only the exact record that supplied this link, including the original turn of a reused task.
    pub fn available(&self, thread: &str, goal: &GoalRevision, status: Option<&GoalStatus>) -> bool {
        let at = |id: &str, turn| self.thread == id && self.turn == turn;
        match &self.target {
            GoalDestination::Source => at(thread, goal.turn),
            GoalDestination::Instruction => goal.changed_turn.is_some_and(|turn| at(thread, turn)),
            GoalDestination::Route { index, .. } => goal.routes.get(*index).is_some_and(|route| {
                !route.independent
                    && !route.unavailable
                    && route
                        .destination
                        .as_ref()
                        .is_some_and(|dest| at(&dest.thread, dest.turn))
            }),
            GoalDestination::Continuation { id, wait, .. } => goal.continuations.iter().any(|entry| {
                let key = if *wait { &entry.wait } else { &entry.task };
                key.as_ref() == Some(id) && at(&entry.thread, entry.return_turn.unwrap_or(entry.source_turn))
            }),
            GoalDestination::Work => goal.scope.as_ref().is_some_and(|scope| {
                thread == self.thread && (scope.turn == Some(self.turn) || scope.waiting_turn == Some(self.turn))
            }),
            GoalDestination::Evidence { index } => status
                .and_then(|s| s.evidence.get(*index))
                .is_some_and(|entry| at(&entry.thread, entry.turn)),
            GoalDestination::Decision { id } => status.is_some_and(|s| {
                s.decisions
                    .iter()
                    .any(|entry| &entry.request == id && at(&entry.thread, entry.turn))
            }),
            GoalDestination::Message => status
                .and_then(|s| s.instruction_turn)
                .is_some_and(|turn| at(thread, turn)),
            GoalDestination::Result { reply } => status
                .and_then(|s| s.result.as_ref())
                .is_some_and(|r| at(&r.thread, r.turn) && *reply == r.has_answer()),
            GoalDestination::Task { id } => status.is_some_and(|s| {
                s.tasks
                    .iter()
                    .any(|t| t.id == *id && t.child.as_ref().is_some_and(|child| at(&child.thread, child.turn)))
            }),
            GoalDestination::Request { .. } => {
                status.is_some_and(|s| self.request().is_some_and(|link| s.requests.contains(&link)))
            }
            GoalDestination::DesktopAsk { id } => status.is_some_and(|s| {
                s.desktop_asks
                    .iter()
                    .any(|ask| ask.id == *id && at(&ask.thread, ask.turn))
            }),
            GoalDestination::Changes => status
                .and_then(|s| s.changes.as_ref())
                .is_some_and(|c| at(&c.thread, c.turn)),
            GoalDestination::Check { id } => status
                .and_then(|s| s.check.as_ref())
                .is_some_and(|check| check.id == *id && at(&check.thread, check.turn)),
            GoalDestination::Wait { id } => status
                .and_then(|s| s.wait.as_ref())
                .is_some_and(|wait| wait.id == *id && at(&wait.thread, wait.turn)),
        }
    }
}

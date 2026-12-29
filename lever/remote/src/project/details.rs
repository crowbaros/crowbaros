// SPDX-License-Identifier: MIT

use super::{local, wire};
use local::{CompactionState, FailureCause, RequestState, RequestWire, TOOL_REQUEST_SECRET, ThreadState, TurnState};
use wire::{Cause, Outcome, State, TurnId};

const MAX_SUGGESTION_CHARS: usize = 240;

/// What Lever tells only a connection that reads the thread's turns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Opened {
    pub(crate) switches: Option<wire::Switches>,
    pub(crate) suggestion: Option<wire::Suggestion>,
}

impl Opened {
    pub(crate) fn read(record: &local::ResumedWire) -> Self {
        Self {
            switches: Some(record.switches.clone()),
            suggestion: record
                .suggestion
                .as_ref()
                .and_then(|suggestion| self::suggestion(suggestion.turn, &suggestion.text)),
        }
    }
}

pub(crate) fn suggestion(turn: u64, text: &str) -> Option<wire::Suggestion> {
    let fits = text.chars().nth(MAX_SUGGESTION_CHARS).is_none() && !text.chars().any(char::is_control);
    (fits && !text.trim().is_empty()).then(|| wire::Suggestion {
        turn: TurnId(turn),
        text: text.to_owned(),
    })
}

pub(super) fn mark(harness: &local::HarnessInfo) -> Option<wire::HarnessMark> {
    let kind = harness.kind?;
    Some(wire::HarnessMark {
        kind: kind.as_str().to_owned(),
        accent: harness
            .accent
            .clone()
            .unwrap_or_else(|| kind.default_accent().to_owned()),
    })
}

pub(super) fn switches(model: &local::ModelInfo) -> Option<Vec<wire::Switch>> {
    let offered = model.switches.as_ref()?;
    Some(
        offered
            .iter()
            .map(|switch| wire::Switch {
                id: switch.id.clone(),
                label: switch.label().to_owned(),
                description: switch.description.clone(),
            })
            .collect(),
    )
}

pub(super) fn thread(
    summary: &local::ThreadSummary,
    status: &local::RemoteStatus,
    opened: Option<&Opened>,
) -> wire::ThreadDetails {
    let instance = summary.instance.as_deref();
    wire::ThreadDetails {
        finished: summary.finished,
        titling: summary.titling,
        last_turn: match summary.state {
            ThreadState::Idle => None,
            ThreadState::Working => Some(State::Running),
            ThreadState::Done => Some(State::Done),
            ThreadState::Stopped => Some(State::Stopped),
            ThreadState::Failed => Some(State::Failed),
            ThreadState::Interrupted | ThreadState::Other(_) => Some(State::Interrupted),
        },
        harness: summary.harness_name.clone(),
        mark: status
            .harnesses
            .iter()
            .find(|harness| instance == Some(harness.id.as_str()))
            .and_then(mark),
        switches: opened.and_then(|opened| opened.switches.clone()),
        suggestion: opened.and_then(|opened| opened.suggestion.clone()),
    }
}

/// Whether a thread's failed message may go to another harness or Model.
pub(crate) fn may_move(thread: Option<&local::ThreadSummary>, delegate: Option<&local::TurnDelegate>) -> bool {
    let parent = thread.and_then(|thread| thread.parent.as_deref());
    let side = thread.and_then(|thread| thread.side.as_deref());
    local::retry_restriction(parent, side, delegate).is_none()
}

pub(super) fn turn(record: &local::TurnWire, thread: Option<&local::ThreadSummary>) -> wire::TurnDetails {
    wire::TurnDetails {
        started: record.started,
        ended: record.ended,
        failure: record.failure.as_ref().map(|failure| wire::Failure {
            cause: match failure.cause {
                FailureCause::Unreachable => Cause::Unreachable,
                FailureCause::NotSignedIn => Cause::NotSignedIn,
                FailureCause::UsageLimit => Cause::UsageLimit,
                FailureCause::RateLimited => Cause::RateLimited,
                FailureCause::ModelUnavailable => Cause::ModelUnavailable,
                FailureCause::HarnessMissing => Cause::HarnessMissing,
                FailureCause::HarnessStopped => Cause::HarnessStopped,
                FailureCause::Other(_) => Cause::Other,
            },
            reason: failure.reason(),
            harness: failure.harness.clone(),
            resets_at: failure.resets_at,
            sign_in: failure.sign_in().is_some(),
        }),
        retry: record.retry.as_ref().map(|retry| wire::Retry {
            warning: retry.ask.clone(),
            leaves_out: retry.leaves_out().map(str::to_owned),
            choose_model: may_move(thread, record.delegate.as_ref()),
        }),
    }
}

/// What became of the newest request about an act, or `None` while it waits.
pub(super) fn outcome(turn: &local::TurnWire, act: &str, subagent: Option<&str>) -> Option<Outcome> {
    let asks = |request: &&RequestWire| {
        request.act.as_deref() == Some(act)
            && request.subagent.as_deref() == subagent
            && request.kind != "question"
            && request.kind != TOOL_REQUEST_SECRET
            && request.secret.is_none()
    };
    let request = turn.requests.iter().rev().find(asks)?;
    match request.state {
        RequestState::Answered => Some(match request.answer.as_deref() {
            Some("once") => Outcome::Allowed,
            Some("always") => Outcome::AlwaysAllowed,
            Some("no" | "never") => Outcome::Declined,
            _ => Outcome::Answered,
        }),
        RequestState::Withdrawn => Some(Outcome::Withdrawn),
        RequestState::Waiting if turn.state == TurnState::Interrupted => Some(Outcome::Withdrawn),
        RequestState::Waiting | RequestState::Other(_) => None,
    }
}

pub(super) fn compaction(at: u32, record: &local::CompactionWire) -> wire::Row {
    wire::Row::Compaction {
        at,
        id: record.id.clone(),
        state: match record.state {
            CompactionState::InProgress => State::Running,
            CompactionState::Completed => State::Done,
            CompactionState::Failed => State::Failed,
            CompactionState::Cancelled => State::Stopped,
            CompactionState::Other(_) => State::Interrupted,
        },
        started: record.started,
        ended: record.ended,
    }
}

#[cfg(test)]
mod tests;

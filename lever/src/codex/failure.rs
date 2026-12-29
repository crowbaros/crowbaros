//! What Codex's own errors say about why a turn was not answered. The names
//! and texts are those of the app-server's `TurnError`.

use super::extras::AccountLimits;
use crate::harness::{Failure, TurnOutcome};
use crowbar_protocol::lever::FailureCause;
use serde_json::Value;

const WAITING_FOR_NETWORK: &str = "Reconnecting... waiting for network";
const LOST_STREAM: &str = "stream disconnected before completion: Transport error: network error";
const RESUMED_TOO_LATE: &str = "Lever ended this turn after Codex waited too long for the network.";
const UNEXPLAINED: &str = "Codex could not complete the turn. Check sign-in, usage limits and connectivity.";

const NOTICES_BEFORE_GIVING_UP: u8 = 2;

#[derive(Default)]
pub(super) struct Offline {
    notices: u8,
    gave_up: bool,
    ended_turn: bool,
}

impl Offline {
    pub(super) fn gives_up_on(&mut self, params: &Value) -> bool {
        if params["willRetry"] != true || params["error"]["message"] != WAITING_FOR_NETWORK || self.gave_up {
            return false;
        }
        self.notices += 1;
        self.gave_up = self.notices >= NOTICES_BEFORE_GIVING_UP;
        self.ended_turn |= self.gave_up;
        self.gave_up
    }

    pub(super) fn heard(&mut self, method: &str, params: &Value) {
        if from_model(method, params) {
            self.notices = 0;
            self.gave_up = false;
        }
    }

    pub(super) fn outcome(&self, turn: &Value, stopping: bool, limits: &AccountLimits) -> TurnOutcome {
        match turn["status"].as_str() {
            Some("completed") => TurnOutcome::Done,
            Some("interrupted") => self.interrupted(stopping),
            _ => failed(&turn["error"], limits),
        }
    }

    fn interrupted(&self, stopping: bool) -> TurnOutcome {
        if stopping || !self.ended_turn {
            TurnOutcome::Stopped
        } else if self.gave_up {
            TurnOutcome::Failed(Failure::new(
                "Codex could not reach its Model and was still waiting for the network.",
                Some(FailureCause::Unreachable),
            ))
        } else {
            TurnOutcome::Failed(RESUMED_TOO_LATE.into())
        }
    }
}

fn from_model(method: &str, params: &Value) -> bool {
    match method {
        "item/agentMessage/delta"
        | "item/plan/delta"
        | "item/reasoning/summaryTextDelta"
        | "item/reasoning/textDelta" => params["delta"].as_str().is_some_and(|delta| !delta.is_empty()),
        "turn/plan/updated" => true,
        "item/started" => matches!(
            params["item"]["type"].as_str(),
            Some(
                "agentMessage"
                    | "plan"
                    | "reasoning"
                    | "commandExecution"
                    | "fileChange"
                    | "mcpToolCall"
                    | "dynamicToolCall"
                    | "collabAgentToolCall"
                    | "webSearch"
                    | "imageView"
                    | "imageGeneration"
            )
        ),
        _ => false,
    }
}

fn failed(error: &Value, limits: &AccountLimits) -> TurnOutcome {
    let message = error["message"].as_str().map(str::trim).filter(|text| !text.is_empty());
    let said = message.map_or_else(|| UNEXPLAINED.into(), |text| Failure::from(text.to_owned()));
    let resets_at = match error["codexErrorInfo"].as_str() {
        Some("usageLimitExceeded") => limits.usage_reset(),
        Some("gatewaySpendLimitExceeded") => limits.spend_reset(),
        _ => None,
    };
    TurnOutcome::Failed(Failure {
        resets_at,
        ..Failure::new(said, cause(error))
    })
}

fn cause(error: &Value) -> Option<FailureCause> {
    let info = &error["codexErrorInfo"];
    if let Some(kind) = info.as_str() {
        return match kind {
            "unauthorized" => Some(FailureCause::NotSignedIn),
            "rateLimitExceeded" => Some(FailureCause::RateLimited),
            "usageLimitExceeded"
            | "gatewaySpendLimitExceeded"
            | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded" => Some(FailureCause::UsageLimit),
            "modelNotFound" | "serverOverloaded" => Some(FailureCause::ModelUnavailable),
            "other" if error["message"].as_str()?.starts_with(LOST_STREAM) => Some(FailureCause::Unreachable),
            _ => None,
        };
    }
    let (_, http) = info.as_object()?.iter().find(|(kind, _)| {
        matches!(
            kind.as_str(),
            "httpConnectionFailed"
                | "responseStreamConnectionFailed"
                | "responseStreamDisconnected"
                | "responseTooManyFailedAttempts"
        )
    })?;
    match http.get("httpStatusCode")? {
        Value::Null => Some(FailureCause::Unreachable),
        status if *status == 401 => Some(FailureCause::NotSignedIn),
        status if *status == 429 => Some(FailureCause::RateLimited),
        _ => None,
    }
}

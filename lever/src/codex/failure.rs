//! What Codex's own errors say about why a turn was not answered. The names
//! and texts are those of the app-server's `TurnError`.

use crate::harness::{Failure, TurnOutcome};
use crowbar_protocol::lever::FailureCause;
use serde_json::Value;

const WAITING_FOR_NETWORK: &str = "Reconnecting... waiting for network";
const LOST_STREAM: &str = "stream disconnected before completion: Transport error: network error";
const UNEXPLAINED: &str = "Codex could not complete the turn. Check sign-in, usage limits and connectivity.";

const NOTICES_BEFORE_GIVING_UP: u8 = 2;

#[derive(Default)]
pub(super) struct Offline {
    notices: u8,
    gave_up: bool,
}

impl Offline {
    pub(super) fn gives_up_on(&mut self, params: &Value) -> bool {
        if params["willRetry"] != true || params["error"]["message"] != WAITING_FOR_NETWORK || self.gave_up {
            return false;
        }
        self.notices += 1;
        self.gave_up = self.notices >= NOTICES_BEFORE_GIVING_UP;
        self.gave_up
    }

    pub(super) fn heard_from_model(&mut self) {
        self.notices = 0;
    }

    pub(super) fn interrupted(&self, stopping: bool) -> TurnOutcome {
        if self.gave_up && !stopping {
            TurnOutcome::Failed(Failure::new(
                "Codex could not reach its Model and was still waiting for the network.",
                Some(FailureCause::Unreachable),
            ))
        } else {
            TurnOutcome::Stopped
        }
    }
}

pub(super) fn failed(error: &Value) -> TurnOutcome {
    let message = error["message"].as_str().map(str::trim).filter(|text| !text.is_empty());
    TurnOutcome::Failed(Failure::new(message.unwrap_or(UNEXPLAINED), cause(error)))
}

fn cause(error: &Value) -> Option<FailureCause> {
    let info = &error["codexErrorInfo"];
    if let Some(kind) = info.as_str() {
        return match kind {
            "unauthorized" => Some(FailureCause::NotSignedIn),
            "usageLimitExceeded"
            | "rateLimitExceeded"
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
        _ => None,
    }
}

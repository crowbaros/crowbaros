//! What Claude Code's own errors say about why a turn was not answered. The
//! names are those of its `api_retry`, `assistant` and `result` messages.

use crate::harness::{Failure, task_failure};
use crowbar_protocol::lever::{FailureCause, StartFailure};
use serde_json::Value;

const TRIES_BEFORE_GIVING_UP: u64 = 5;
const RESUMED_TOO_LATE: &str = "Lever ended this turn after Claude Code tried too many times to reach its Model.";

#[derive(Default)]
pub(super) struct ApiFailure {
    cause: Option<FailureCause>,
    rejected: bool,
    resets_at: Option<i64>,
    gave_up: Option<Failure>,
    ended_turn: bool,
}

impl ApiFailure {
    pub(super) fn gives_up_on(&mut self, retry: &Value) -> bool {
        if self.gave_up.is_some() || retry["attempt"].as_u64().is_none_or(|n| n < TRIES_BEFORE_GIVING_UP) {
            return false;
        }
        self.gave_up = match &retry["error_status"] {
            Value::Null => Some(Failure::new(
                "Claude Code could not reach its Model after several tries.",
                Some(FailureCause::Unreachable),
            )),
            status if *status == 401 => Some(Failure::new(
                "The sign-in Claude Code has was refused after several tries.",
                Some(FailureCause::NotSignedIn),
            )),
            _ => None,
        };
        self.ended_turn |= self.gave_up.is_some();
        self.gave_up.is_some()
    }

    pub(super) fn gave_up(&self) -> bool {
        self.gave_up.is_some()
    }

    pub(super) fn heard_from_model(&mut self) {
        self.cause = None;
        self.rejected = false;
        self.resets_at = None;
        self.gave_up = None;
    }

    pub(super) fn rate_limit(&mut self, info: &Value) {
        self.rejected = info["status"] == "rejected";
        self.resets_at = info["resetsAt"].as_i64().or_else(|| {
            (info["rateLimitType"] == "overage" && info["overageStatus"] == "rejected")
                .then(|| info["overageResetsAt"].as_i64())
                .flatten()
        });
    }

    pub(super) fn reported(&mut self, message: &Value) {
        self.cause = cause(message);
    }

    pub(super) fn end(&mut self, result: &Value, message: String) -> Failure {
        let known = self.cause.take().or_else(|| cause(result));
        if let Some(failure) = self.gave_up.take() {
            return failure;
        }
        if self.ended_turn && known.is_none() && result["subtype"] == "error_during_execution" {
            return RESUMED_TOO_LATE.into();
        }
        if self.rejected && matches!(known, None | Some(FailureCause::RateLimited | FailureCause::UsageLimit)) {
            return Failure {
                resets_at: self.resets_at,
                ..Failure::new(message, Some(FailureCause::UsageLimit))
            };
        }
        Failure::new(message, known)
    }
}

fn cause(message: &Value) -> Option<FailureCause> {
    match message["api_error"].as_str() {
        Some("connection_failed") => return Some(FailureCause::Unreachable),
        Some("no_credential") => return Some(FailureCause::NotSignedIn),
        _ => {}
    }
    if message["error"] == "billing_error" {
        return Some(FailureCause::UsageLimit);
    }
    match message["api_error_status"].as_u64()? {
        401 => Some(FailureCause::NotSignedIn),
        429 => Some(FailureCause::RateLimited),
        529 => Some(FailureCause::ModelUnavailable),
        404 if message["api_error_type"] == "not_found_error" => Some(FailureCause::ModelUnavailable),
        _ => None,
    }
}

pub(super) fn startup_error(result: &Value) -> bool {
    result["parent_tool_use_id"].is_null()
        && result.get("num_turns").is_none_or(|turns| turns == 0)
        && (result["is_error"] == true || result["subtype"] == "error_during_execution")
}

pub(super) fn result_error(result: &Value) -> String {
    let errors = result["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if errors.is_empty() {
        result["result"].as_str().unwrap_or_default().trim().to_string()
    } else {
        errors.join("; ")
    }
}

pub(super) fn startup(reason: Option<&str>, detail: String) -> Failure {
    let advice = match reason {
        Some("config_file_invalid") => task_failure::CONFIG_FILE,
        Some("org_config_required_unavailable") => task_failure::ORG_SETTINGS,
        Some("org_config_refused") => task_failure::ORG_REFUSED,
        Some("org_signin_ended") => task_failure::ORG_SIGN_IN,
        _ => return Failure::passing(detail, StartFailure::Exited),
    };
    let message = if detail.is_empty() {
        advice.to_owned()
    } else {
        format!("{advice}\n{detail}")
    };
    Failure::new(
        message,
        (reason == Some("org_signin_ended")).then_some(FailureCause::NotSignedIn),
    )
}

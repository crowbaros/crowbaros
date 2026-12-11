// SPDX-License-Identifier: MIT

use super::words::{ActState, ErrorCode, RequestState, SubagentState, ThreadState, TurnState};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn is_false(b: &bool) -> bool {
    !*b
}

pub(super) fn default_idle() -> ThreadState {
    ThreadState::Idle
}

pub(super) fn default_other() -> String {
    "other".to_string()
}

pub(super) fn default_act_title() -> String {
    "Act".to_string()
}

pub(super) fn default_subagent_title() -> String {
    "Subagent".to_string()
}

pub(super) fn default_pending() -> ActState {
    ActState::Pending
}

pub(super) fn default_waiting() -> String {
    "waiting".to_string()
}

pub(super) fn default_request_waiting() -> RequestState {
    RequestState::Waiting
}

pub(super) fn default_subagent_done() -> SubagentState {
    SubagentState::Done
}

pub(super) fn default_turn_done() -> TurnState {
    TurnState::Done
}

pub(super) fn default_answer_role() -> String {
    "answer".to_string()
}

pub(super) fn default_error_code() -> ErrorCode {
    ErrorCode::Error
}

pub(super) fn default_error_message() -> String {
    "The Agent could not carry out that request.".to_string()
}

pub(super) fn default_failed_message() -> String {
    "The Agent failed to answer.".to_string()
}

/// Distinguishes an absent field (`None`) from an explicit `null` (`Some(None)`)
/// or value (`Some(Some(v))`) in `ThreadUpdated`.
pub(super) fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

/// Ignores malformed `context` payloads instead of dropping the whole message.
pub(super) fn deserialize_lenient_context<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    Ok(val.and_then(|v| {
        if v.is_null() {
            None
        } else {
            serde_json::from_value(v).ok()
        }
    }))
}

/// Skips malformed array items instead of rejecting the entire payload, and
/// treats `null` or non-array values as an empty list.
pub(super) fn deserialize_lenient_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let Value::Array(items) = Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

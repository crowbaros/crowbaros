use super::{MAX_PERSON_WAIT_MS, TOOL_REQUEST_THREAD, unsafe_launch_character};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) const THREAD_REQUEST_WAIT: Duration = Duration::from_millis(MAX_PERSON_WAIT_MS);
const MAX_REASON_BYTES: usize = 1024;
const MAX_SEARCH_BYTES: usize = 256;

pub(super) fn definition() -> Value {
    json!({
        "name": TOOL_REQUEST_THREAD,
        "description": format!("Ask the person to choose one of their threads for you to read, when they want you to use a thread that read_thread and list_threads cannot reach. They see your reason and a list only they can search. Returns that thread's thread_id, title and project. read_thread then works on it until this turn ends or they take it back. A call waits up to {} seconds. If they need longer, ask again. Works in the main session of a turn the person started.", THREAD_REQUEST_WAIT.as_secs()),
        "inputSchema": {
            "type": "object",
            "required": ["reason"],
            "additionalProperties": false,
            "properties": {
                "reason": {"type": "string", "minLength": 1, "maxLength": MAX_REASON_BYTES, "description": "What you will use the thread for, in one sentence."},
                "search": {"type": "string", "maxLength": MAX_SEARCH_BYTES, "description": "The person's own words for the thread. They filter the person's list. You are not told whether they match."}
            }
        },
        "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ThreadAsk {
    pub reason: String,
    pub search: Option<String>,
}

impl ThreadAsk {
    pub(crate) fn parse(value: &Value) -> Result<Self, &'static str> {
        let invalid = "Give a one-line reason and, if the person described the thread, their words as search.";
        let mut ask = Self::deserialize(value).map_err(|_| invalid)?;
        let plain = |text: &str, max: usize| text.len() <= max && !text.contains(unsafe_launch_character);
        ask.reason = ask.reason.trim().to_owned();
        ask.search = ask
            .search
            .map(|words| words.trim().to_owned())
            .filter(|words| !words.is_empty());
        if ask.reason.is_empty()
            || !plain(&ask.reason, MAX_REASON_BYTES)
            || ask
                .search
                .as_deref()
                .is_some_and(|words| !plain(words, MAX_SEARCH_BYTES))
        {
            return Err(invalid);
        }
        Ok(ask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_for_a_thread_takes_one_plain_reason_and_optional_words() {
        let ask = ThreadAsk::parse(&json!({"reason":" Review it ","search":"  "})).unwrap();
        assert_eq!((ask.reason.as_str(), ask.search), ("Review it", None));
        for arguments in [
            json!({}),
            json!(null),
            json!({"reason":" "}),
            json!({"reason":"two\nlines"}),
            json!({"reason":"x".repeat(MAX_REASON_BYTES + 1)}),
            json!({"reason":"Review","search":"x".repeat(MAX_SEARCH_BYTES + 1)}),
            json!({"reason":"Review","search":"\u{202e}"}),
            json!({"reason":"Review","thread_id":"t-1"}),
        ] {
            assert!(ThreadAsk::parse(&arguments).is_err(), "{arguments}");
        }
    }
}

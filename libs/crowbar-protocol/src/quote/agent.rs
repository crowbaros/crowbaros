// SPDX-License-Identifier: MIT
//! What an app asks of the Agent's surface over the quote intake socket: a new
//! thread for a request of the person's, or a thread that is there. The shell
//! answers either with one [`AgentReply`], and refuses both to any program but
//! the person's own.

use super::{QuoteErrorKind, QuoteRequest, QuoteSubmitError, exchange};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Maximum UTF-8 length of the words in an [`AgentRequest::Ask`].
pub const MAX_ASK_BYTES: usize = 2_000;

/// A request to the Agent's surface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRequest {
    /// Opens the surface on a new thread with these words, and sends them when
    /// the Agent is ready.
    Ask { text: String },
    /// Opens the surface on this thread. It changes nothing in it.
    OpenThread { thread: String },
}

impl AgentRequest {
    /// Refuses words and a thread ID the shell would not take.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Ask { text } if text.trim().is_empty() => Err("Write what to ask the Agent.".into()),
            Self::Ask { text } if text.len() > MAX_ASK_BYTES => {
                Err(format!("Ask the Agent in {MAX_ASK_BYTES} bytes or less."))
            }
            Self::Ask { text } if text.chars().any(|c| c.is_control() && c != '\n') => {
                Err("Ask the Agent in plain text.".into())
            }
            Self::Ask { .. } => Ok(()),
            Self::OpenThread { thread } if crowbar_ipc::cgroup::is_valid_thread_cgroup_name(thread) => Ok(()),
            Self::OpenThread { .. } => Err("That is not a thread's ID.".into()),
        }
    }
}

/// The shell's answer to an [`AgentRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentReply {
    /// The words are in a new thread.
    Asked {
        /// Why they wait there as a draft for the person to send, in words for
        /// the person. `None` once they are on their way to the Agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waits: Option<String>,
    },
    /// The surface shows the thread.
    Opened,
    /// Nothing was opened, with the reason in words for the person.
    Error { kind: QuoteErrorKind, message: String },
}

/// One request on the quote intake socket: a quote, or one to the Agent's
/// surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntakeRequest {
    Quote(Box<QuoteRequest>),
    Agent(AgentRequest),
}

impl IntakeRequest {
    /// Reads the request in a frame by its `op`.
    pub fn read(frame: &[u8]) -> Result<Self, serde_json::Error> {
        #[derive(Deserialize)]
        struct Op {
            op: String,
        }
        match serde_json::from_slice::<Op>(frame)?.op.as_str() {
            "ask" | "open_thread" => serde_json::from_slice(frame).map(Self::Agent),
            _ => serde_json::from_slice(frame).map(|quote| Self::Quote(Box::new(quote))),
        }
    }
}

/// Asks the Agent for something in a new thread, over the quote intake socket
/// at `path`. The answer is why the words wait as a draft, or `None` once they
/// were sent.
pub fn ask_at(path: &Path, text: &str, timeout: Duration) -> Result<Option<String>, QuoteSubmitError> {
    match request(path, &AgentRequest::Ask { text: text.into() }, timeout)? {
        AgentReply::Asked { waits } => Ok(waits),
        other => Err(unexpected(other)),
    }
}

/// Opens the Agent's surface on a thread, over the quote intake socket at
/// `path`.
pub fn open_thread_at(path: &Path, thread: &str, timeout: Duration) -> Result<(), QuoteSubmitError> {
    match request(path, &AgentRequest::OpenThread { thread: thread.into() }, timeout)? {
        AgentReply::Opened => Ok(()),
        other => Err(unexpected(other)),
    }
}

fn request(path: &Path, request: &AgentRequest, timeout: Duration) -> Result<AgentReply, QuoteSubmitError> {
    request.validate().map_err(QuoteSubmitError::Validation)?;
    exchange(path, request, timeout).map(|(_, reply)| reply)
}

fn unexpected(reply: AgentReply) -> QuoteSubmitError {
    match reply {
        AgentReply::Error { kind, message } => QuoteSubmitError::Rejected { kind, message },
        AgentReply::Asked { .. } | AgentReply::Opened => {
            QuoteSubmitError::Transport("The shell answered another request".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn each_request_is_read_by_its_op_and_a_quote_is_never_one_to_the_agent() {
        let read = |value: serde_json::Value| IntakeRequest::read(value.to_string().as_bytes());
        let ask = AgentRequest::Ask {
            text: "Find an app".into(),
        };
        assert_eq!(
            read(json!({"op": "ask", "text": "Find an app"})).unwrap(),
            IntakeRequest::Agent(ask)
        );
        let open = AgentRequest::OpenThread {
            thread: "t-0123456789ab".into(),
        };
        assert_eq!(
            read(json!({"op": "open_thread", "thread": "t-0123456789ab"})).unwrap(),
            IntakeRequest::Agent(open)
        );
        assert!(matches!(
            read(json!({"op": "submit", "text": "notes"})).unwrap(),
            IntakeRequest::Quote(_)
        ));
        for bad in [
            json!({"op": "ask"}),
            json!({"op": "ask", "text": "a", "send": true}),
            json!({"op": "open_thread"}),
            json!({"op": "submit", "text": "a", "thread": "t-1"}),
            json!({"op": "send", "text": "a"}),
            json!({"text": "a"}),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
        for ask in [
            json!({"op": "ask", "text": "a"}),
            json!({"op": "open_thread", "thread": "t"}),
        ] {
            assert!(serde_json::from_value::<QuoteRequest>(ask).is_err());
        }
    }

    #[test]
    fn a_reply_says_why_words_wait_only_when_they_do() {
        for (reply, wire) in [
            (AgentReply::Asked { waits: None }, json!({"reply": "asked"})),
            (
                AgentReply::Asked {
                    waits: Some("Lever is offline.".into()),
                },
                json!({"reply": "asked", "waits": "Lever is offline."}),
            ),
            (AgentReply::Opened, json!({"reply": "opened"})),
            (
                AgentReply::Error {
                    kind: QuoteErrorKind::Unavailable,
                    message: "Desktop is locked".into(),
                },
                json!({"reply": "error", "kind": "unavailable", "message": "Desktop is locked"}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&reply).unwrap(), wire);
            assert_eq!(serde_json::from_value::<AgentReply>(wire).unwrap(), reply);
        }
    }

    proptest! {
        #[test]
        fn words_are_taken_only_as_plain_text_within_the_limit(text in any::<String>(), repeat in 1usize..400) {
            let text = text.repeat(repeat);
            let is_plain = !text.chars().any(|c| c.is_control() && c != '\n');
            let taken = !text.trim().is_empty() && text.len() <= MAX_ASK_BYTES && is_plain;
            prop_assert_eq!(AgentRequest::Ask { text }.validate().is_ok(), taken);
        }

        #[test]
        fn a_thread_s_id_can_name_no_path_and_hold_no_space(thread in any::<String>()) {
            if (AgentRequest::OpenThread { thread: thread.clone() }).validate().is_ok() {
                prop_assert!(!thread.is_empty() && !thread.contains(['/', '.', ' ', '\n']));
            }
        }
    }
}

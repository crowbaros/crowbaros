// SPDX-License-Identifier: MIT
//! A no at Fulcrum's ask, as the root helper writes it and a caller reads it
//! back (ADR 0054).
//!
//! The root helper answers a no with [`AskRefusal::CODE`] and
//! [`AskRefusal::message`], and a caller tells it from every other error
//! with [`ask_refusal`]. No caller matches the message's text itself.

use super::RootErrorCode;

const REFUSED_AT_THE_ASK: &str = "Refused at Fulcrum's ask";
const STOPPED_AT_THE_ASK: &str = "Stopped at Fulcrum's ask";

/// How an ask ended with a no, so that nothing ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskRefusal {
    /// Fulcrum answered no for any reason but a Stop: most often, the person
    /// said no to the act.
    Refused,
    /// A Stop refused it: the person stopped the Agent.
    Stopped,
}

impl AskRefusal {
    /// The code the root helper's error carries for either no.
    pub const CODE: RootErrorCode = RootErrorCode::PermissionDenied;

    const fn start(self) -> &'static str {
        match self {
            Self::Refused => REFUSED_AT_THE_ASK,
            Self::Stopped => STOPPED_AT_THE_ASK,
        }
    }

    /// The message the root helper's error carries for this no.
    pub fn message(self) -> String {
        match self {
            Self::Refused => format!("{REFUSED_AT_THE_ASK}."),
            Self::Stopped => format!("{STOPPED_AT_THE_ASK}: the person stopped the Agent."),
        }
    }
}

/// Which no at Fulcrum's ask an error of the root helper's is, or `None` for
/// any other error: one with another `code`, or with a `message` that starts
/// as neither no's does.
pub fn ask_refusal(code: RootErrorCode, message: &str) -> Option<AskRefusal> {
    if code != AskRefusal::CODE {
        return None;
    }
    [AskRefusal::Refused, AskRefusal::Stopped]
        .into_iter()
        .find(|refusal| message.starts_with(refusal.start()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root_helper::RootReply;
    use serde_json::json;

    fn reply(refusal: AskRefusal) -> RootReply {
        RootReply::Error {
            code: AskRefusal::CODE,
            message: refusal.message(),
        }
    }

    const EVERY_CODE: [RootErrorCode; 7] = [
        RootErrorCode::InvalidInput,
        RootErrorCode::Conflict,
        RootErrorCode::Unavailable,
        RootErrorCode::PermissionDenied,
        RootErrorCode::CorruptState,
        RootErrorCode::IoError,
        RootErrorCode::Internal,
    ];

    #[test]
    fn each_no_goes_on_the_wire_as_permission_denied_with_its_own_message() {
        assert_eq!(AskRefusal::Refused.message(), "Refused at Fulcrum's ask.");
        assert_eq!(
            AskRefusal::Stopped.message(),
            "Stopped at Fulcrum's ask: the person stopped the Agent."
        );
        assert_eq!(
            serde_json::to_value(reply(AskRefusal::Refused)).unwrap(),
            json!({"reply": "error", "code": "permission-denied", "message": "Refused at Fulcrum's ask."})
        );
        assert_eq!(
            serde_json::to_value(reply(AskRefusal::Stopped)).unwrap(),
            json!({
                "reply": "error",
                "code": "permission-denied",
                "message": "Stopped at Fulcrum's ask: the person stopped the Agent."
            })
        );
    }

    #[test]
    fn each_no_is_read_back_as_itself() {
        for refusal in [AskRefusal::Refused, AskRefusal::Stopped] {
            assert_eq!(ask_refusal(AskRefusal::CODE, &refusal.message()), Some(refusal));
            let RootReply::Error { code, message } = reply(refusal) else {
                panic!("a no is an error");
            };
            assert_eq!(ask_refusal(code, &message), Some(refusal));
        }
    }

    #[test]
    fn a_no_is_known_by_how_its_message_starts() {
        for (message, refusal) in [
            ("Refused at Fulcrum's ask", AskRefusal::Refused),
            ("Refused at Fulcrum's ask: the desktop is locked.", AskRefusal::Refused),
            ("Stopped at Fulcrum's ask", AskRefusal::Stopped),
            ("Stopped at Fulcrum's ask.", AskRefusal::Stopped),
            ("Stopped at Fulcrum's ask: for another reason.", AskRefusal::Stopped),
        ] {
            assert_eq!(
                ask_refusal(RootErrorCode::PermissionDenied, message),
                Some(refusal),
                "{message}"
            );
        }
    }

    #[test]
    fn the_same_messages_under_another_code_are_not_a_no_at_the_ask() {
        for code in EVERY_CODE {
            if code == RootErrorCode::PermissionDenied {
                continue;
            }
            for refusal in [AskRefusal::Refused, AskRefusal::Stopped] {
                assert_eq!(ask_refusal(code, &refusal.message()), None, "{code:?} {refusal:?}");
            }
        }
    }

    #[test]
    fn a_message_that_starts_as_neither_no_does_is_not_a_no_at_the_ask() {
        for message in [
            "",
            "Refused",
            "Refused at Fulcrum's as",
            "Refused at Fulcrum\u{2019}s ask.",
            "refused at Fulcrum's ask.",
            " Refused at Fulcrum's ask.",
            "Refused at the ask.",
            "Stopped at Fulcrum's as",
            "stopped at Fulcrum's ask: the person stopped the Agent.",
            "The act was Stopped at Fulcrum's ask: the person stopped the Agent.",
            "Refused: Fulcrum's confirmation did not match the exact requested act.",
            "Wrong password, 3 times. Nothing ran.",
            "Base keeps 'crowbar-lever' up.",
        ] {
            for code in EVERY_CODE {
                assert_eq!(ask_refusal(code, message), None, "{code:?} {message:?}");
            }
        }
    }
}

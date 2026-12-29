// SPDX-License-Identifier: MIT
//! Why a turn was not answered, and what the person may do about it.

use super::words::FailureCause;
use serde::{Deserialize, Serialize};

/// What a person can put in the composer in place of a Retry that may do
/// work twice.
pub const CONTINUE_MESSAGE: &str =
    "Continue from where you stopped. Check what already finished, and do not repeat it.";

/// Tells the person that an assignment has ended and what lets its result
/// reach the parent, whose newest turn waits for a retry.
pub const RESULT_WAITS: &str = "The result of an assignment waits. It follows once you retry or send another message.";

/// Why a turn was not answered, with the harness it ran on. The harness is
/// kept with the turn, since the thread can move to another one later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnFailure {
    pub cause: FailureCause,
    /// The account's reset time in Unix seconds, when the harness reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub harness: String,
    /// Whether a sign-in Lever offers for the instance is what the turn waits
    /// for. A harness can ask for one that only its own program handles.
    #[serde(default, skip_serializing_if = "super::serde_helpers::is_false")]
    pub offers_sign_in: bool,
}

impl TurnFailure {
    /// The reason in one sentence for the person, or `None` for a cause this
    /// build does not know.
    pub fn reason(&self) -> Option<String> {
        let harness = &self.harness;
        Some(match self.cause {
            FailureCause::Unreachable => format!("{harness} could not reach its Model. Check your connection."),
            FailureCause::NotSignedIn => format!("{harness} needs you to sign in."),
            FailureCause::UsageLimit => format!("{harness} has reached a usage limit."),
            FailureCause::RateLimited => format!("{harness} received too many requests. Try again shortly."),
            FailureCause::ModelUnavailable => format!("{harness} cannot use this Model right now."),
            FailureCause::HarnessMissing => format!("{harness} could not start. Check that it is installed."),
            FailureCause::HarnessStopped => format!("{harness} stopped before it finished."),
            FailureCause::Other(_) => return None,
        })
    }

    pub fn reason_with_reset(&self, local: Option<String>) -> Option<String> {
        let mut reason = self.reason()?;
        if self.cause == FailureCause::UsageLimit
            && let Some(time) = local
        {
            reason.push_str(&format!(" It resets at {time}."));
        }
        Some(reason)
    }

    /// Whether the next message would meet the same trouble. Lever then keeps
    /// the messages and the results of assignments that wait behind the turn
    /// until the person goes on.
    pub fn stops_queue(&self) -> bool {
        matches!(
            self.cause,
            FailureCause::Unreachable
                | FailureCause::NotSignedIn
                | FailureCause::UsageLimit
                | FailureCause::RateLimited
                | FailureCause::HarnessMissing
        )
    }

    /// The instance to sign in to, when that is what the turn waits for.
    pub fn sign_in(&self) -> Option<&str> {
        self.instance.as_deref().filter(|_| self.offers_sign_in)
    }
}

/// Offered on a thread's newest turn when the person may send its message
/// again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryOffer {
    /// What to ask first, because work the turn did may happen twice.
    /// Absent when the turn ran nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    /// The message had Shares, which are never sent again.
    #[serde(default, skip_serializing_if = "super::serde_helpers::is_false")]
    pub leaves_out_shares: bool,
}

impl RetryOffer {
    /// What the person should know the message sent again will lack.
    pub fn leaves_out(&self) -> Option<&'static str> {
        self.leaves_out_shares
            .then_some("Retry leaves out what you shared with this message.")
    }
}

/// Asks for a turn's message to be sent again, in place of a `send`
/// request's own text and attachments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendRetry {
    /// The turn the person saw fail. Lever refuses one that is no longer the
    /// newest.
    pub turn: u64,
    /// The person was asked and chose to go on although work may happen twice.
    #[serde(default, skip_serializing_if = "super::serde_helpers::is_false")]
    pub repeat: bool,
    /// Send once at the reset reported on this turn, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

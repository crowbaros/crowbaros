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

/// Why only an ordinary Retry is available for a message at a usage limit.
pub fn retry_restriction(
    parent: Option<&super::TaskParent>,
    side: Option<&super::SideOrigin>,
    delegate: Option<&super::TurnDelegate>,
) -> Option<&'static str> {
    if parent.is_some_and(|parent| !parent.independent) || side.is_some_and(|side| !side.independent) {
        Some("This thread stays on its harness so the parent can track its work and access.")
    } else if parent.is_some_and(|parent| parent.access.limited()) {
        Some("This child can only read. Choose Retry to check its original session and access.")
    } else if delegate.is_some() {
        Some("This message names a delegate. Choose Retry to check its folder and access again.")
    } else {
        None
    }
}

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

    /// A local reset time can only belong to an account limit.
    pub fn reset_after(&self, now: i64) -> Option<i64> {
        self.resets_at
            .filter(|at| self.cause == FailureCause::UsageLimit && *at > now)
    }

    pub fn reason_with_reset(&self, local: Option<&str>, now: i64) -> Option<String> {
        let reason = self.reason()?;
        Some(match (&self.cause, self.resets_at, local) {
            (FailureCause::UsageLimit, Some(at), Some(time)) if at > now => format!("{reason} It resets at {time}."),
            (FailureCause::UsageLimit, Some(_), Some(time)) => format!("{reason} Its reset was due at {time}."),
            _ => reason,
        })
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

/// The destination and the source settings the person saw when confirming a move.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryMove {
    pub instance: String,
    pub model: String,
    pub cwd: String,
    pub mode: String,
}

/// What the person needs to know before confirming a move and retry.
pub fn retry_move_notice(destination: &str) -> String {
    format!("{destination} uses its own plan. It resumes a shared session or gets a shortened history.")
}

impl super::HarnessInstanceStatus {
    /// The same access on a signed-in destination, subject to its offer in this folder.
    pub fn retry_mode<'a>(&self, source: &'a str) -> Option<&'a str> {
        let kind = self.config.kind;
        if !self.config.enabled
            || !self.installed
            || self.keyring_locked
            || self.state != super::InstanceState::SignedIn
        {
            return None;
        }
        let mode = match source {
            mode if super::is_auto_mode(mode) => kind.starting_mode("auto"),
            "full-access" | "unrestricted" => kind.starting_mode("full-access"),
            _ => source,
        };
        (super::is_known_mode(mode)
            && kind.permits_mode(mode)
            && kind.configured_access() == super::AccessMode::parse(mode).is_some()
            && (super::same_access(source, mode) || super::is_auto_mode(source) && super::is_auto_mode(mode)))
        .then_some(mode)
    }

    /// Models the person may pick to continue with the same access in the offered folder.
    pub fn retry_models<'a>(
        &'a self,
        source: &str,
        offer: &'a super::Offer,
    ) -> impl Iterator<Item = &'a super::ModelInfo> {
        let mode = self.retry_mode(source);
        let supported = offer.supported && offer.modes.iter().any(|m| Some(m.id.as_str()) == mode);
        let auto = mode.is_some_and(super::is_auto_mode);
        offer.models.iter().filter(move |model| {
            supported
                && !model.added
                && !self.config.models.hidden.contains(&model.id)
                && !(auto && model.auto_unavailable)
        })
    }
}

/// Asks for a turn's message to be sent again, in place of a `send`
/// request's own text and attachments.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Move and send now, after confirmation. Incompatible with a clock wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_to: Option<Box<RetryMove>>,
}

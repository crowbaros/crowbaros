use super::super::proposed::Proposed;
use super::super::wire::{ReplyFrame, RequestOutcome};
use super::DelegateStatus;
use crowbar_protocol::lever::{DelegateAccess, ErrorCode};

pub(super) const UNVERIFIED: &str = "The folder or sign-in could not be verified. Check the assignment again.";

pub(super) enum Refusal {
    Access(String),
    Unavailable(String),
    Status(DelegateStatus),
    Request(RequestOutcome),
}

impl From<RequestOutcome> for Refusal {
    fn from(outcome: RequestOutcome) -> Self {
        let reply = outcome.reply.as_ref();
        match reply
            .and_then(ReplyFrame::refusal_code)
            .zip(reply.and_then(ReplyFrame::refusal_message))
        {
            Some((ErrorCode::Refused, reason)) => Self::Access(reason.to_owned()),
            _ => Self::Request(outcome),
        }
    }
}

impl Refusal {
    pub(super) fn recorded(self, asked: Option<DelegateAccess>) -> Result<Proposed, RequestOutcome> {
        let (reason, unavailable) = match self {
            Self::Access(reason) => (reason, false),
            Self::Unavailable(reason) => (reason, true),
            Self::Status(status) => (status.label().to_owned(), true),
            Self::Request(outcome) => return Err(outcome),
        };
        Ok(Proposed::Refused {
            access: asked.unwrap_or(DelegateAccess::Parent),
            reason,
            unavailable,
        })
    }
}

pub(super) fn denied(reason: impl Into<String>) -> Refusal {
    Refusal::Access(reason.into())
}

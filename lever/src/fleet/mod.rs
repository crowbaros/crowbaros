mod hub;
mod transport;
mod trust;
mod worker;

pub(crate) use hub::{Fleet, MAX_CONNECTIONS, Update};
pub(crate) use worker::{ProjectContact, ProjectJob, Route, Transfer};

use crowbar_protocol::lever::{
    DefinitionPath, ErrorCode, FleetCopy, FleetMachine, FleetPair, FleetReply, ProjectPlace,
};
use std::borrow::Cow;

pub(crate) fn saved_pairs(state: &std::path::Path) -> Option<(FleetMachine, Vec<FleetPair>)> {
    let trust = trust::Trust::new(state.to_owned());
    match trust.list().ok()? {
        FleetReply::List {
            local: Some(local),
            pairs,
        } => Some((local, pairs)),
        _ => None,
    }
}

type Result<T> = std::result::Result<T, Failure>;

pub(crate) fn linked_target_id(
    owner: &FleetPair,
    thread: &str,
    place: &ProjectPlace,
    copy: Option<&FleetCopy>,
) -> Result<String> {
    crate::store::fleet_digest(&(owner, thread, place, copy)).map_err(|_| Failure::Verification)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Storage,
    Identity,
    Name,
    AlreadyPaired,
    PairingLimit,
    InvalidCode,
    Unpaired,
    Address,
    Unavailable,
    HomeSelection,
    HomeLocal,
    HomeConflict,
    HomePrivate,
    HomeFile(Box<DefinitionPath>),
    HomeRoute,
    ProjectFolder,
    AssignmentRoute,
    UnknownAnswer,
    Verification,
    Expired,
    Cancelled,
    Step,
    Busy,
    Size,
}

impl Failure {
    pub(crate) fn explanation(&self) -> (ErrorCode, Cow<'static, str>) {
        use ErrorCode::{InvalidRequest, Refused, StorageError, Working};
        let (code, message) = match self {
            Self::Storage => (
                StorageError,
                "Lever could not read or save the private fleet record. Check the state folder and its permissions.",
            ),
            Self::Identity => (
                Refused,
                "This machine already has a name. Check it with crowbar-agent fleet list.",
            ),
            Self::Name => (
                InvalidRequest,
                "Use up to 48 letters, numbers, spaces, dots, hyphens or underscores for the machine name.",
            ),
            Self::AlreadyPaired => (
                Refused,
                "These machines are already paired. Remove the old pairing before pairing again.",
            ),
            Self::PairingLimit => (
                Refused,
                "The list of paired machines is full. Remove a pairing before adding another.",
            ),
            Self::InvalidCode => (
                InvalidRequest,
                "Check the one-time code and enter it again while the offer is open.",
            ),
            Self::Unpaired => (
                Refused,
                "This pairing is no longer available. Check both machines before pairing again.",
            ),
            Self::Address => (
                InvalidRequest,
                "Choose one machine address and a port. Only a listener can ask for a free port with 0.",
            ),
            Self::Unavailable => (
                Refused,
                "The machine is unavailable or the connection closed. Check the address and the other machine.",
            ),
            Self::HomeSelection => (
                Refused,
                "Check the selected definitions and removals at the current revision. Leave out private or invalid text.",
            ),
            Self::HomeLocal => (
                Refused,
                "Lever could not read the local definition. Check the Agent’s home and try again.",
            ),
            Self::HomeConflict => (
                Refused,
                "The local definition changed during review. Compare the two versions again before saving.",
            ),
            Self::HomePrivate => (
                Refused,
                "Keep private values, files and Shares out of shared definitions.",
            ),
            Self::HomeFile(path) => {
                return (
                    Refused,
                    format!("Check {path} for private values, hidden characters or invalid text. Leave it out to share the other files.").into(),
                );
            }
            Self::HomeRoute => (
                Refused,
                "These definitions are no longer available. Check the pairing and start a fresh review.",
            ),
            Self::ProjectFolder => (
                Refused,
                "The project folder is missing or changed. Check it on this machine.",
            ),
            Self::AssignmentRoute => (
                Refused,
                "This assignment route is unavailable. Check the receiving thread and the address from fleet accept.",
            ),
            Self::UnknownAnswer => (
                Refused,
                "Lever could not confirm delivery of the answer. Check the request on its own machine before trying again.",
            ),
            Self::Verification => (
                Refused,
                "The machines could not verify one another. Check both identities and use a fresh code if pairing.",
            ),
            Self::Expired => (Refused, "The pairing code expired. Start a new offer."),
            Self::Cancelled => (
                Refused,
                "Pairing or routing ended. Check both machines before trying again.",
            ),
            Self::Step => (
                InvalidRequest,
                "This choice no longer matches the request. Start again on the same connection.",
            ),
            Self::Busy => (Working, "Lever is busy checking other requests. Try again shortly."),
            Self::Size => (
                InvalidRequest,
                "This request is too large. Answer it on the machine that asked.",
            ),
        };
        (code, message.into())
    }
}

impl From<std::io::Error> for Failure {
    fn from(_: std::io::Error) -> Self {
        Self::Unavailable
    }
}

impl From<snow::Error> for Failure {
    fn from(_: snow::Error) -> Self {
        Self::Verification
    }
}

#[derive(Clone)]
pub(crate) struct IncomingTask {
    pub(crate) route: Route,
    pub(crate) call: Box<crowbar_protocol::lever::FleetTaskCall>,
    pub(crate) reply: std::sync::mpsc::Sender<crowbar_protocol::lever::FleetReport>,
}

pub(crate) enum TaskCheck {
    Inspect(IncomingTask),
    Send {
        contact: i64,
        call: Box<crowbar_protocol::lever::FleetTaskCall>,
        address: std::net::SocketAddr,
    },
}
